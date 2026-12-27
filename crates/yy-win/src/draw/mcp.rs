//! Diagram tools applied to the visible tab through the normal document history.

use super::*;
use crate::mcp as api;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MAX_EDITS: usize = 400;
const MAX_OBJECTS: usize = 200;

pub(super) fn tools() -> Vec<Value> {
    let mut tools = api::document_tools(".yyd or .drawio", ".yyd");
    let page = json!({"type":"integer","minimum":1,"description":"1-based page number. Defaults to the active page."});
    let ids = json!({"type":"array","maxItems":MAX_OBJECTS,"items":{"type":"integer","minimum":1}});
    let revision = json!({"type":"string"});
    let target = json!({"anyOf":[{"type":"integer","minimum":1},{"type":"string","description":"Key of an earlier object in the batch."}]});
    let label = json!({"type":"string"});
    let number = json!({"type":"number"});
    let color = json!({"type":"integer","minimum":0,"maximum":0xFFFFFF,"description":"RGB color as a decimal integer."});
    let object_edit = |name: &str, mut props: Value, required: &[&str]| {
        props["op"] = json!({"const":name});
        let fields: Vec<_> = ["op"].into_iter().chain(required.iter().copied()).collect();
        api::schema(props, &fields)
    };
    let ops = [
        object_edit(
            "add_node",
            json!({"key":label,"shape":{"type":"string","description":"Rectangle, Rounded, Ellipse, Diamond, Cylinder, Cloud, Text, Frame, or another yydraw shape name."},"icon_index":{"type":"integer","minimum":0,"description":"Bundled icon from draw_find_icons. Omit shape when using an icon."},"x":number,"y":number,"width":number,"height":number,"label":label,"fill":color,"stroke":color}),
            &["x", "y"],
        ),
        object_edit(
            "update_node",
            json!({"id":target,"x":number,"y":number,"width":number,"height":number,"label":label,"fill":color,"stroke":color}),
            &["id"],
        ),
        object_edit(
            "add_connector",
            json!({"key":label,"from":target,"to":target,"label":label,"orthogonal":{"type":"boolean"},"color":color}),
            &["from", "to"],
        ),
        object_edit(
            "update_connector",
            json!({"id":target,"label":label,"orthogonal":{"type":"boolean"},"arrow_start":{"type":"boolean"},"arrow_end":{"type":"boolean"},"color":color}),
            &["id"],
        ),
        object_edit(
            "delete",
            json!({"ids":{"type":"array","minItems":1,"maxItems":MAX_EDITS,"items":target}}),
            &["ids"],
        ),
    ];
    tools.extend([
        api::tool("draw_find_icons", "Search built-in diagram icons by name, alias or category. Use icon_index in draw_apply.", api::schema(json!({"query":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":100}}), &["query"]), true),
        api::tool("draw_read", "Read editable shapes and connectors from a page. Paginate with offset or pass explicit IDs. Geometry uses DIPs.", api::schema(json!({"page":page,"ids":ids,"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":MAX_OBJECTS}}), &[]), true),
        api::tool("draw_apply", "Apply a batch of diagram edits as one undo step and show the affected objects. Use a key to connect shapes created earlier in the same call. Use new_page to start on a new page.", api::schema(json!({"page":page,"new_page":label,"if_revision":revision,"focus":{"type":"boolean","default":true},"operations":{"type":"array","maxItems":MAX_EDITS,"items":{"oneOf":ops}}}), &["operations"]), false),
        api::tool("draw_focus", "Show a page, select objects and fit the view to them. Omit IDs to fit the page contents.", api::schema(json!({"tab":{"type":"integer","minimum":1,"description":"Tab ID returned by get_state."},"page":page,"ids":ids,"if_revision":revision}), &[]), false),
    ]);
    tools
}

pub(super) fn title(hwnd: HWND) {
    unsafe {
        let _ = SetWindowTextW(
            hwnd,
            &HSTRING::from(format!("yydraw{}", api::title_suffix())),
        );
    }
}

pub(super) fn status(text: &str) {
    with(|a| a.status(text));
}

pub(super) fn call(name: &str, input: Value, reply: &api::Reply) -> Option<api::ToolResult> {
    with(|app| match name {
        "open_document" | "save_document" => match start_io(app, name, input) {
            Ok(Some(state)) => Some(Ok(state)),
            Ok(None) => {
                app.mcp_reply = Some(reply.clone());
                None
            }
            Err(e) => Some(Err(e)),
        },
        _ => Some(call_on_app(app, name, input)),
    })
    .unwrap_or_else(|| Some(Err("The application window is unavailable".into())))
}

fn call_on_app(app: &mut App, name: &str, input: Value) -> api::ToolResult {
    match name {
        "get_state" => {
            api::args::<Empty>(input)?;
            Ok(state(app))
        }
        "draw_read" => read(app, api::args(input)?),
        "draw_find_icons" => find_icons(api::args(input)?),
        "draw_apply" => apply(app, api::args(input)?),
        "draw_focus" => focus(app, api::args(input)?),
        "undo" | "redo" => {
            let args: api::Revision = api::args(input)?;
            editable(app, args.if_revision.as_deref())?;
            let tab = app.current();
            let changed = if name == "undo" && tab.history.can_undo() {
                tab.history.undo(&mut tab.doc);
                true
            } else if name == "redo" && tab.history.can_redo() {
                tab.history.redo(&mut tab.doc);
                true
            } else {
                false
            };
            if changed {
                sync_saved_page(tab);
                tab.selected.clear();
                refresh(app);
            }
            Ok(json!({"changed":changed,"state":state(app)}))
        }
        _ => Err("Unknown diagram tool".into()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IconQuery {
    query: String,
    limit: Option<usize>,
}

fn find_icons(input: IconQuery) -> api::ToolResult {
    let limit = input.limit.unwrap_or(20);
    if input.query.trim().is_empty() || input.query.len() > 256 || !(1..=100).contains(&limit) {
        return Err("Provide a query of 1–256 bytes and a limit of 1–100".into());
    }
    let mut hits: Vec<_> = catalog::all()
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            search::find(&input.query, &e.name, &e.keywords, &e.category_path())
                .map(|m| (i, e, m.score))
        })
        .collect();
    hits.sort_by_key(|&(i, _, score)| (std::cmp::Reverse(score), i));
    let icons: Vec<_> = hits.into_iter().take(limit).map(|(i,e,_)| json!({"icon_index":i,"name":e.name,"vendor":e.vendor,"category":e.category})).collect();
    Ok(json!({"icons":icons}))
}

fn start_io(app: &mut App, name: &str, input: Value) -> std::result::Result<Option<Value>, String> {
    if name == "open_document" {
        editable(app, None)?;
        let input: api::Open = api::args(input)?;
        let path = api::local_path(&input.path)?;
        if !api::extension(&path, "yyd") && !api::extension(&path, "drawio") {
            return Err("Choose a .yyd or .drawio file".into());
        }
        if let Some(i) = app.tabs.iter().position(|tab| {
            tab.path
                .as_ref()
                .is_some_and(|p| crate::draw_sheet::same_path(p, &path))
        }) {
            app.tab = i;
            refresh(app);
            return Ok(Some(state(app)));
        }
        app.begin_open(path, None);
    } else {
        let args: api::Save = api::args(input)?;
        editable(app, args.if_revision.as_deref())?;
        let target = api::save_path(&args, app.current().path.as_deref(), "yyd")?;
        if app.tabs.iter().enumerate().any(|(i, tab)| {
            i != app.tab
                && tab
                    .path
                    .as_ref()
                    .is_some_and(|p| crate::draw_sheet::same_path(p, &target.path))
        }) {
            return Err("The destination belongs to another open tab".into());
        }
        app.queue_save(target.path, target.create_new);
    }
    Ok(None)
}

fn revision(app: &App) -> String {
    format!("{}:{}", app.tabs[app.tab].uid, app.revision)
}

pub(super) fn state(app: &App) -> Value {
    let tab = &app.tabs[app.tab];
    let pages: Vec<_> = tab
        .doc
        .pages
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (nodes, lines) = page_items(&tab.doc, i);
            json!({"page":i+1,"name":p.name,"shapes":nodes.len(),"connectors":lines.len()})
        })
        .collect();
    let tabs: Vec<_> = app
        .tabs
        .iter()
        .map(|t| json!({"id":t.uid,"path":t.path,"imported_from":t.imported,"dirty":t.dirty()}))
        .collect();
    json!({"revision":revision(app),"tab":tab.uid,"path":tab.path,"dirty":tab.dirty(),"busy":app.work.is_some(),
        "editing":app.property_dirty || app.drag.is_some() || tab.editing.is_some(),"page":tab.doc.active_page+1,
        "pages":pages,"tabs":tabs,"selection":tab.selected,"can_undo":tab.history.can_undo(),"can_redo":tab.history.can_redo()})
}

fn editable(app: &App, expected: Option<&str>) -> std::result::Result<(), String> {
    api::check_revision(expected, &revision(app))?;
    if app.work.is_some() {
        return Err("The application is completing another document operation".into());
    }
    if app.property_dirty
        || app.drag.is_some()
        || app.palette_state.drag.is_some()
        || app.tabs[app.tab].editing.is_some()
    {
        return Err("Finish the ongoing canvas or properties edit in the window before changing the document".into());
    }
    Ok(())
}

fn page_index(doc: &Document, page: Option<usize>) -> std::result::Result<usize, String> {
    let page = page.unwrap_or(doc.active_page + 1);
    if !(1..=doc.pages.len()).contains(&page) {
        return Err(format!("Page must be between 1 and {}", doc.pages.len()));
    }
    Ok(page - 1)
}

fn page_items(doc: &Document, page: usize) -> (&[Node], &[Connector]) {
    if page == doc.active_page {
        (&doc.nodes, &doc.connectors)
    } else {
        (&doc.pages[page].nodes, &doc.pages[page].connectors)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    page: Option<usize>,
    ids: Option<Vec<Id>>,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

fn read(app: &App, input: Read) -> api::ToolResult {
    let doc = &app.tabs[app.tab].doc;
    let page = page_index(doc, input.page)?;
    let (nodes, lines) = page_items(doc, page);
    let limit = input.limit.unwrap_or(MAX_OBJECTS);
    if !(1..=MAX_OBJECTS).contains(&limit)
        || input
            .ids
            .as_ref()
            .is_some_and(|ids| ids.len() > MAX_OBJECTS)
    {
        return Err(format!("Request at most {MAX_OBJECTS} objects at a time"));
    }
    if let Some(ids) = &input.ids {
        for id in ids {
            if !nodes.iter().any(|n| n.id == *id) && !lines.iter().any(|l| l.id == *id) {
                return Err(format!("Object {id} does not exist on page {}", page + 1));
            }
        }
    }
    enum Object<'a> {
        Shape(&'a Node),
        Line(&'a Connector),
    }
    let mut items = nodes
        .iter()
        .map(|n| (n.id, Object::Shape(n)))
        .chain(lines.iter().map(|l| (l.id, Object::Line(l))))
        .filter(|(id, _)| input.ids.as_ref().is_none_or(|ids| ids.contains(id)))
        .skip(input.offset)
        .take(limit + 1);
    let objects: Vec<_> = items.by_ref().take(limit).map(|(_, object)| match object {
        Object::Shape(n) => json!({"type":"shape","id":n.id,"shape":n.shape,"label":n.label,"bounds":n.rect,
            "fill":n.fill,"stroke":n.stroke,"locked":n.locked,"layer":n.layer,"asset":n.asset,"group":n.group}),
        Object::Line(l) => json!({"type":"connector","id":l.id,"from":l.start,"to":l.end,"label":l.label,"waypoints":l.waypoints,
            "orthogonal":l.orthogonal,"color":l.color,"arrow_start":l.arrow_start,"arrow_end":l.arrow_end,"layer":l.layer}),
    }).collect();
    let next = items.next().map(|_| input.offset + limit);
    Ok(json!({"revision":revision(app),"page":page+1,"objects":objects,"next_offset":next}))
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum ObjectId {
    Id(Id),
    Key(String),
}

impl ObjectId {
    fn resolve(&self, keys: &BTreeMap<String, Id>) -> std::result::Result<Id, String> {
        match self {
            Self::Id(id) => Ok(*id),
            Self::Key(key) => keys
                .get(key)
                .copied()
                .ok_or_else(|| format!("No earlier object with key '{key}'")),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    AddNode {
        key: Option<String>,
        shape: Option<String>,
        icon_index: Option<usize>,
        x: f64,
        y: f64,
        width: Option<f64>,
        height: Option<f64>,
        label: Option<String>,
        fill: Option<u32>,
        stroke: Option<u32>,
    },
    UpdateNode {
        id: ObjectId,
        x: Option<f64>,
        y: Option<f64>,
        width: Option<f64>,
        height: Option<f64>,
        label: Option<String>,
        fill: Option<u32>,
        stroke: Option<u32>,
    },
    AddConnector {
        key: Option<String>,
        from: ObjectId,
        to: ObjectId,
        label: Option<String>,
        orthogonal: Option<bool>,
        color: Option<u32>,
    },
    UpdateConnector {
        id: ObjectId,
        label: Option<String>,
        orthogonal: Option<bool>,
        arrow_start: Option<bool>,
        arrow_end: Option<bool>,
        color: Option<u32>,
    },
    Delete {
        ids: Vec<ObjectId>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Apply {
    page: Option<usize>,
    new_page: Option<String>,
    if_revision: Option<String>,
    focus: Option<bool>,
    operations: Vec<Edit>,
}

fn apply(app: &mut App, args: Apply) -> api::ToolResult {
    editable(app, args.if_revision.as_deref())?;
    let tab = app.current();
    let mut doc = tab.doc.clone();
    let result = edit_document(&mut doc, args.page, args.new_page, args.operations)?;
    let before = std::mem::replace(&mut tab.doc, doc);
    tab.history.commit(before, &tab.doc);
    sync_saved_page(tab);
    tab.selected = result.affected.clone();
    if args.focus.unwrap_or(true) {
        fit(app);
    }
    refresh(app);
    Ok(json!({"created":result.created,"affected":result.affected,"state":state(app)}))
}

struct Edited {
    affected: Vec<Id>,
    created: BTreeMap<String, Id>,
}

fn edit_document(
    doc: &mut Document,
    page: Option<usize>,
    new_page: Option<String>,
    operations: Vec<Edit>,
) -> std::result::Result<Edited, String> {
    if operations.len() > MAX_EDITS || (operations.is_empty() && new_page.is_none()) {
        return Err(format!(
            "Provide 1 to {MAX_EDITS} edits, or specify new_page"
        ));
    }
    if let Some(name) = new_page {
        if page.is_some() {
            return Err("Specify page or new_page".into());
        }
        if doc.pages.iter().any(|p| p.name == name) {
            return Err(format!("A page named '{name}' already exists"));
        }
        doc.add_page(name)?;
    } else {
        doc.switch_page(page_index(doc, page)?)?;
    }
    let mut result = Edited {
        affected: Vec::new(),
        created: BTreeMap::new(),
    };
    for (index, edit) in operations.into_iter().enumerate() {
        if let Err(e) = edit_one(doc, &mut result, edit) {
            return Err(format!("Edit {}: {e}", index + 1));
        }
    }
    result
        .affected
        .retain(|id| present(doc, *id) && doc.is_visible(*id));
    result.affected.sort_unstable();
    result.affected.dedup();
    result.created.retain(|_, id| {
        doc.node(*id).is_some() || doc.connectors.iter().any(|line| line.id == *id)
    });
    doc.validate()?;
    Ok(result)
}

fn edit_one(
    doc: &mut Document,
    result: &mut Edited,
    edit: Edit,
) -> std::result::Result<(), String> {
    let (id, key) = match edit {
        Edit::AddNode {
            key,
            shape,
            icon_index,
            x,
            y,
            width,
            height,
            label,
            fill,
            stroke,
        } => {
            if !doc
                .layers
                .iter()
                .any(|layer| layer.id == doc.active_layer && layer.visible)
            {
                return Err("Choose a visible active layer".into());
            }
            if icon_index.is_some() && shape.is_some() {
                return Err("Specify shape or icon_index".into());
            }
            let asset = icon_index.map(|i| catalog::place(doc, i)).transpose()?;
            let shape = if asset.is_some() {
                Shape::Icon
            } else {
                shape
                    .as_deref()
                    .map(shape_named)
                    .transpose()?
                    .unwrap_or(Shape::Rectangle)
            };
            let id = doc.add_node(shape, Point::new(x, y), asset);
            let node = doc.nodes.last_mut().unwrap();
            node.rect.x = x;
            node.rect.y = y;
            if let Some(w) = width {
                node.rect.w = w;
            }
            if let Some(h) = height {
                node.rect.h = h;
            }
            format_node(node, label, fill, stroke)?;
            (id, key)
        }
        Edit::UpdateNode {
            id,
            x,
            y,
            width,
            height,
            label,
            fill,
            stroke,
        } => {
            let id = id.resolve(&result.created)?;
            let node = doc
                .nodes
                .iter_mut()
                .find(|n| n.id == id)
                .ok_or_else(|| format!("No shape {id} on this page"))?;
            if node.locked {
                return Err(format!("Shape {id} is locked"));
            }
            if let Some(v) = x {
                node.rect.x = v;
            }
            if let Some(v) = y {
                node.rect.y = v;
            }
            if let Some(v) = width {
                node.rect.w = v;
            }
            if let Some(v) = height {
                node.rect.h = v;
            }
            format_node(node, label, fill, stroke)?;
            (id, None)
        }
        Edit::AddConnector {
            key,
            from,
            to,
            label,
            orthogonal,
            color,
        } => {
            if !doc
                .layers
                .iter()
                .any(|layer| layer.id == doc.active_layer && layer.visible)
            {
                return Err("Choose a visible active layer".into());
            }
            let from = from.resolve(&result.created)?;
            let to = to.resolve(&result.created)?;
            let a = doc
                .node(from)
                .ok_or_else(|| format!("No endpoint shape {from} on this page"))?
                .rect
                .center();
            let b = doc
                .node(to)
                .ok_or_else(|| format!("No endpoint shape {to} on this page"))?
                .rect
                .center();
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let (start, end) = if from == to {
                (1, 0)
            } else if dx.abs() >= dy.abs() {
                if dx >= 0. { (1, 3) } else { (3, 1) }
            } else if dy >= 0. {
                (2, 0)
            } else {
                (0, 2)
            };
            let id = doc.connect(
                Endpoint::Attached {
                    node: from,
                    side: start,
                },
                Endpoint::Attached {
                    node: to,
                    side: end,
                },
                orthogonal.unwrap_or(true),
            );
            let line = doc.connectors.last_mut().unwrap();
            if let Some(label) = label {
                line.label = label;
            }
            set_color(&mut line.color, color)?;
            (id, key)
        }
        Edit::UpdateConnector {
            id,
            label,
            orthogonal,
            arrow_start,
            arrow_end,
            color,
        } => {
            let id = id.resolve(&result.created)?;
            let line = doc
                .connectors
                .iter_mut()
                .find(|line| line.id == id)
                .ok_or_else(|| format!("No connector {id} on this page"))?;
            if let Some(v) = label {
                line.label = v;
            }
            if let Some(v) = orthogonal {
                line.orthogonal = v;
            }
            if let Some(v) = arrow_start {
                line.arrow_start = v;
            }
            if let Some(v) = arrow_end {
                line.arrow_end = v;
            }
            set_color(&mut line.color, color)?;
            (id, None)
        }
        Edit::Delete { ids } => {
            if ids.is_empty() || ids.len() > MAX_EDITS {
                return Err(format!("Select 1 to {MAX_EDITS} objects to delete"));
            }
            let ids = ids
                .iter()
                .map(|id| id.resolve(&result.created))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            for id in doc.with_contents(&ids) {
                if let Some(n) = doc.node(id) {
                    if n.locked {
                        return Err(format!("Shape {id} is locked"));
                    }
                } else if !doc.connectors.iter().any(|line| line.id == id) {
                    return Err(format!("Object {id} does not exist on this page"));
                }
            }
            doc.delete(&ids);
            return Ok(());
        }
    };
    if let Some(key) = key {
        if key.trim().is_empty()
            || key.len() > 128
            || result.created.insert(key.clone(), id).is_some()
        {
            return Err(format!(
                "Object key must be unique and 1–128 bytes: '{key}'"
            ));
        }
    }
    result.affected.push(id);
    Ok(())
}

fn shape_named(name: &str) -> std::result::Result<Shape, String> {
    SHAPES
        .iter()
        .find(|(s, label)| *label == name || format!("{s:?}").eq_ignore_ascii_case(name))
        .map(|(shape, _)| *shape)
        .ok_or_else(|| format!("Unknown built-in shape '{name}'"))
}

fn format_node(
    node: &mut Node,
    label: Option<String>,
    fill: Option<u32>,
    stroke: Option<u32>,
) -> std::result::Result<(), String> {
    if let Some(v) = label {
        node.label = v;
    }
    set_color(&mut node.fill, fill)?;
    set_color(&mut node.stroke, stroke)
}

fn set_color(dest: &mut u32, color: Option<u32>) -> std::result::Result<(), String> {
    if let Some(color) = color {
        if color > 0xFFFFFF {
            return Err("RGB color must be in 0–16777215".into());
        }
        *dest = color;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Focus {
    tab: Option<u64>,
    page: Option<usize>,
    if_revision: Option<String>,
    #[serde(default)]
    ids: Vec<Id>,
}

fn focus(app: &mut App, args: Focus) -> api::ToolResult {
    editable(app, args.if_revision.as_deref())?;
    if args.ids.len() > MAX_OBJECTS {
        return Err(format!("Select at most {MAX_OBJECTS} objects"));
    }
    let index = args
        .tab
        .map(|id| {
            app.tabs
                .iter()
                .position(|t| t.uid == id)
                .ok_or_else(|| format!("Unknown tab {id}"))
        })
        .transpose()?
        .unwrap_or(app.tab);
    let tab = &mut app.tabs[index];
    if tab.editing.is_some() {
        return Err("Finish editing the group in the target tab".into());
    }
    let page = page_index(&tab.doc, args.page)?;
    let previous = tab.doc.active_page;
    tab.doc.switch_page(page)?;
    if let Some(id) = args
        .ids
        .iter()
        .find(|id| !present(&tab.doc, **id) || !tab.doc.is_visible(**id))
    {
        tab.doc.switch_page(previous)?;
        return Err(format!("Object {id} is missing or hidden on this page"));
    }
    // Page navigation is not itself a document edit.
    sync_saved_page(tab);
    tab.selected = args.ids;
    app.tab = index;
    fit(app);
    refresh(app);
    Ok(state(app))
}

fn present(doc: &Document, id: Id) -> bool {
    doc.node(id).is_some() || doc.connectors.iter().any(|line| line.id == id)
}

fn sync_saved_page(tab: &mut Tab) {
    if tab.doc.active_page < tab.saved.pages.len() {
        let _ = tab.saved.switch_page(tab.doc.active_page);
    }
}

fn fit(app: &mut App) {
    let (_, _, w, h) = app.viewport();
    let dpi = app.dpi;
    let tab = app.current();
    let bounds = tab
        .selected
        .iter()
        .filter_map(|id| tab.doc.node(*id).map(|n| n.rect))
        .reduce(Rect::union)
        .map(|r| r.expand(48.))
        .unwrap_or_else(|| tab.doc.bounds());
    tab.zoom = ((f64::from(w) / bounds.w).min(f64::from(h) / bounds.h) / dpi).clamp(0.1, 2.);
    tab.origin = Point::new(bounds.x, bounds.y);
}

fn refresh(app: &mut App) {
    app.properties();
    app.rebuild_palette();
    app.refresh_tabs();
    app.invalidate();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_diagram_batch_resolves_new_object_keys_and_returns_only_visible_live_selection() {
        let mut doc = Document::default();
        let args: Apply = api::args(json!({"new_page":"配線図","operations":[
            {"op":"add_node","key":"a","x":64,"y":64,"label":"入口"},
            {"op":"add_node","key":"b","x":296,"y":64,"label":"台帳"},
            {"op":"add_connector","key":"ab","from":"a","to":"b","label":"同期"},
            {"op":"add_node","key":"discard","x":0,"y":0},
            {"op":"delete","ids":["discard"]}
        ]}))
        .unwrap();
        let edited = edit_document(&mut doc, args.page, args.new_page, args.operations).unwrap();
        let line = doc
            .connectors
            .iter()
            .find(|l| l.id == edited.created["ab"])
            .unwrap();
        assert!(matches!(line.start,Endpoint::Attached{node,..} if node == edited.created["a"]));
        assert!(matches!(line.end,Endpoint::Attached{node,..} if node == edited.created["b"]));
        assert!(!edited.created.contains_key("discard"));
        assert_eq!(edited.affected.len(), 3);
        assert_eq!(doc.active_page, 1);
    }
}
