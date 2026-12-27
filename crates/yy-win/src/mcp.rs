//! MCP over stdio. Tool calls run on the owning window's UI thread.

use std::cell::RefCell;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

pub const REQUEST: u32 = WM_APP + 181;
pub const DISCONNECTED: u32 = WM_APP + 182;
pub const TOGGLE: u16 = 0xfe01;
const MAX_REQUEST: usize = 4 * 1024 * 1024;
const MAX_RESULT: usize = 4 * 1024 * 1024;
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub type ToolResult = Result<Value, String>;
pub type Reply = Sender<ToolResult>;
type Handler = fn(&str, Value, &Reply) -> Option<ToolResult>;

struct Request {
    tool: String,
    arguments: Value,
    reply: Sender<ToolResult>,
}

struct Window {
    requests: Receiver<Request>,
    call: Handler,
    status: fn(&str),
    paused: bool,
    connected: bool,
}

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

pub fn start(
    hwnd: HWND,
    name: &'static str,
    tools: Vec<Value>,
    call: Handler,
    status: fn(&str),
) -> windows::core::Result<()> {
    unsafe {
        let root = GetMenu(hwnd);
        let menu = CreatePopupMenu()?;
        AppendMenuW(menu, MF_STRING, usize::from(TOGGLE), w!("AI操作を一時停止"))?;
        AppendMenuW(root, MF_POPUP, menu.0 as usize, w!("MCP"))?;
        DrawMenuBar(hwnd)?;
    }
    let (tx, requests) = mpsc::channel();
    let handle = hwnd.0 as isize;
    std::thread::Builder::new()
        .name(format!("{name}-mcp"))
        .spawn(move || {
            if let Err(e) = serve(
                io::stdin().lock(),
                io::stdout().lock(),
                name,
                &tools,
                |tool, arguments| {
                    let (reply, response) = mpsc::channel();
                    tx.send(Request {
                        tool: tool.into(),
                        arguments,
                        reply,
                    })
                    .map_err(|_| "The application window closed".to_owned())?;
                    post(handle, REQUEST).map_err(|e| e.to_string())?;
                    response
                        .recv()
                        .map_err(|_| "The application window closed".to_owned())?
                },
            ) {
                eprintln!("{name} MCP: {e}");
            }
            let _ = post(handle, DISCONNECTED);
        })
        .map_err(|e| {
            windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), e.to_string())
        })?;
    WINDOW.with(|w| {
        *w.borrow_mut() = Some(Window {
            requests,
            call,
            status,
            paused: false,
            connected: true,
        })
    });
    status("MCP 接続を受け付けています");
    Ok(())
}

fn post(handle: isize, msg: u32) -> windows::core::Result<()> {
    unsafe { PostMessageW(Some(HWND(handle as *mut _)), msg, WPARAM(0), LPARAM(0)) }
}

pub fn title_suffix() -> &'static str {
    WINDOW.with(|w| match w.borrow().as_ref() {
        Some(window) if window.connected && !window.paused => " [MCP]",
        Some(window) if window.connected => " [MCP 一時停止]",
        Some(_) => " [MCP 切断]",
        None => "",
    })
}

pub fn toggle(hwnd: HWND) {
    WINDOW.with(|w| {
        if let Some(w) = w.borrow_mut().as_mut()
            && w.connected
        {
            w.paused = !w.paused;
            let state = if w.paused { MF_CHECKED } else { MF_UNCHECKED };
            unsafe {
                CheckMenuItem(GetMenu(hwnd), u32::from(TOGGLE), (MF_BYCOMMAND | state).0);
            }
            (w.status)(if w.paused {
                "MCP 操作を一時停止しました"
            } else {
                "MCP 操作を再開しました"
            });
        }
    });
}

pub fn disconnected() {
    WINDOW.with(|w| {
        if let Some(w) = w.borrow_mut().as_mut() {
            w.connected = false;
            (w.status)("MCP 接続が終了しました");
        }
    });
}

pub fn dispatch() {
    let request = WINDOW.with(|w| {
        let w = w.borrow();
        let w = w.as_ref()?;
        Some((w.requests.try_recv().ok()?, w.call, w.status, w.paused))
    });
    if let Some((request, call, status, paused)) = request {
        let result = if paused {
            Some(Err(
                "MCP operations are paused in the application window".into()
            ))
        } else {
            status(&format!("MCP: {} を実行中", request.tool));
            call(&request.tool, request.arguments, &request.reply)
        };
        if let Some(result) = result {
            status(&match &result {
                Ok(_) => format!("MCP: {} が完了しました", request.tool),
                Err(e) => format!("MCP: {} — {e}", request.tool),
            });
            let _ = request.reply.send(result);
        }
    }
}

fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    name: &str,
    tools: &[Value],
    mut call: impl FnMut(&str, Value) -> ToolResult,
) -> io::Result<()> {
    let mut line = Vec::new();
    let mut session = Protocol {
        name,
        tools,
        version: None,
        ready: false,
    };
    loop {
        line.clear();
        let mut frame = (&mut input).take((MAX_REQUEST + 1) as u64);
        if frame.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let response = if line.len() > MAX_REQUEST {
            if !line.ends_with(b"\n") {
                input.skip_until(b'\n')?;
            }
            Some(error(Value::Null, -32700, "MCP message exceeds 4 MiB"))
        } else {
            match serde_json::from_slice(&line) {
                Ok(request) => session.handle(request, &mut call),
                Err(_) => Some(error(Value::Null, -32700, "Invalid JSON")),
            }
        };
        if let Some(response) = response {
            serde_json::to_writer(&mut output, &response)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

struct Protocol<'a> {
    name: &'a str,
    tools: &'a [Value],
    version: Option<&'static str>,
    ready: bool,
}

impl Protocol<'_> {
    fn handle(
        &mut self,
        request: Value,
        call: &mut impl FnMut(&str, Value) -> ToolResult,
    ) -> Option<Value> {
        let id = request.get("id");
        let Some(method) = request
            .get("method")
            .and_then(Value::as_str)
            .filter(|_| request["jsonrpc"] == "2.0")
        else {
            return Some(error(Value::Null, -32600, "Invalid JSON-RPC request"));
        };
        let Some(id) = id.cloned() else {
            if method == "notifications/initialized" && self.version.is_some() {
                self.ready = true;
            }
            return None;
        };
        if !id.is_string() && id.as_i64().is_none() && id.as_u64().is_none() {
            return Some(error(
                Value::Null,
                -32600,
                "Request ID must be a string or integer",
            ));
        }
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        if !params.is_object() {
            return Some(error(id, -32602, "Parameters must be an object"));
        }
        let result = match method {
            "initialize" if self.version.is_none() => {
                let Some(requested) = params["protocolVersion"].as_str() else {
                    return Some(error(id, -32602, "protocolVersion is required"));
                };
                let version = VERSIONS
                    .iter()
                    .copied()
                    .find(|v| *v == requested)
                    .unwrap_or(VERSIONS[0]);
                self.version = Some(version);
                json!({"protocolVersion":version, "capabilities":{"tools":{"listChanged":false}},
                    "serverInfo":{"name":self.name,"version":env!("CARGO_PKG_VERSION")},
                    "instructions":"Tools operate on the visible application window. Read get_state first, batch related edits, and save explicitly when requested. Use if_revision to avoid editing a changed document."})
            }
            "ping" => json!({}),
            _ if !self.ready => return Some(error(id, -32002, "Initialize the MCP session first")),
            "tools/list" if params.get("cursor").is_none() => json!({"tools":self.tools}),
            "tools/list" => return Some(error(id, -32602, "There is no next page of tools")),
            "tools/call" => {
                let Some(name) = params["name"].as_str() else {
                    return Some(error(id, -32602, "Tool name is required"));
                };
                if !self.tools.iter().any(|tool| tool["name"] == name) {
                    return Some(error(id, -32602, &format!("Unknown tool: {name}")));
                }
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if !arguments.is_object() {
                    return Some(error(id, -32602, "Tool arguments must be an object"));
                }
                let structured = self.version.is_some_and(|v| v >= "2025-06-18");
                tool_response(call(name, arguments), structured)
            }
            _ => return Some(error(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

fn tool_response(result: ToolResult, structured: bool) -> Value {
    let result = result.and_then(|value| {
        let text = value.to_string();
        if text.len() > MAX_RESULT {
            return Err("The result exceeds 4 MiB. Request a smaller range or page.".into());
        }
        let mut response = json!({"content":[{"type":"text","text":text}],"isError":false});
        if structured {
            response["structuredContent"] = value;
        }
        Ok(response)
    });
    result.unwrap_or_else(|e| json!({"content":[{"type":"text","text":e}],"isError":true}))
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub fn schema(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

pub fn tool(name: &str, description: &str, input: Value, read_only: bool) -> Value {
    json!({"name":name,"description":description,"inputSchema":input,"annotations":{"readOnlyHint":read_only}})
}

pub fn document_tools(formats: &str, native: &str) -> Vec<Value> {
    vec![
        tool(
            "get_state",
            "Inspect the visible document, selection, and revision.",
            schema(json!({}), &[]),
            true,
        ),
        tool(
            "open_document",
            &format!("Open a local {formats} document in the window."),
            schema(json!({"path":{"type":"string"}}), &["path"]),
            false,
        ),
        tool(
            "save_document",
            &format!(
                "Save the active document in {native} format. Omit path to save to its current native path. Existing alternate paths require overwrite."
            ),
            schema(
                json!({"path":{"type":"string"},"overwrite":{"type":"boolean"},"if_revision":{"type":"string"}}),
                &[],
            ),
            false,
        ),
        tool(
            "undo",
            "Undo one normal edit or one MCP batch.",
            revision_schema(),
            false,
        ),
        tool(
            "redo",
            "Redo one normal edit or one MCP batch.",
            revision_schema(),
            false,
        ),
    ]
}

fn revision_schema() -> Value {
    schema(json!({"if_revision":{"type":"string"}}), &[])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    pub path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Save {
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub overwrite: bool,
    pub if_revision: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    pub if_revision: Option<String>,
}

pub fn args<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| format!("Invalid arguments: {e}"))
}

pub fn check_revision(expected: Option<&str>, actual: &str) -> Result<(), String> {
    if expected.is_some_and(|version| version != actual) {
        return Err("The active document changed. Call get_state and read the affected objects or cells again.".into());
    }
    Ok(())
}

pub fn local_path(path: &Path) -> Result<PathBuf, String> {
    let raw = path.as_os_str().to_string_lossy();
    if raw.is_empty() || raw.contains("://") {
        return Err("Provide a local file path".into());
    }
    std::path::absolute(path).map_err(|e| e.to_string())
}

pub fn extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case(extension))
}

pub struct Destination {
    pub path: PathBuf,
    pub create_new: bool,
}

pub fn save_path(args: &Save, current: Option<&Path>, native: &str) -> Result<Destination, String> {
    let path = args
        .path
        .as_deref()
        .or(current.filter(|p| extension(p, native)))
        .ok_or_else(|| format!("Provide a .{native} save path"))?;
    let path = local_path(path)?;
    if !extension(&path, native) {
        return Err(format!("The output path must end in .{native}"));
    }
    let create_new =
        !args.overwrite && !current.is_some_and(|old| crate::draw_sheet::same_path(old, &path));
    let target = |path| Ok(Destination { path, create_new });
    match path.symlink_metadata() {
        Ok(_) if create_new => Err(
            "The destination already exists. Choose a new path or explicitly request overwrite."
                .into(),
        ),
        Ok(_) => target(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => target(path),
        Err(e) => Err(e.to_string()),
    }
}

/// Publish the completed file without replacing a destination created by another process.
pub fn write_destination<T>(
    path: &Path,
    create_new: bool,
    write: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<T> {
    if !create_new {
        return write(path);
    }
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("Provide a file path with a directory"))?;
    // A sibling keeps relative document references correct and permits an atomic move.
    let staged = tempfile::NamedTempFile::new_in(dir)?.into_temp_path();
    let result = write(&staged)?;
    staged.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdio_negotiates_dispatches_and_omits_notification_replies() {
        let input = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":"list","method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_state"}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"missing"}}),
        ].iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        let mut out = Vec::new();
        serve(
            io::Cursor::new(input),
            &mut out,
            "test",
            &document_tools("local", ".test"),
            |name, arguments| {
                assert_eq!(name, "get_state");
                assert_eq!(arguments, json!({}));
                Ok(json!({"active":true}))
            },
        )
        .unwrap();
        let rows: Vec<Value> = std::str::from_utf8(&out)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(rows[1]["id"], "list");
        assert_eq!(rows[2]["result"]["structuredContent"]["active"], true);
        assert_eq!(rows[3]["error"]["code"], -32602);
    }

    #[test]
    fn new_mcp_destination_does_not_replace_a_file_created_before_commit() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("diagram.yyd");
        let result = write_destination(&target, true, |staged| {
            std::fs::write(staged, b"MCP result")?;
            std::fs::write(&target, b"existing document")
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"existing document");
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }
}
