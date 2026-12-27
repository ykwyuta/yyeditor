//! SQL Server・Oracle は組み込みのドライバー（[`DbReadFn`]）で読む。ほかのデータベースのデータは、Windows の ADO（OLE DB の接続）か [`super::odbc`] で読む。

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSIDFromProgID, COINIT_APARTMENTTHREADED, CoCreateInstance,
    CoInitializeEx, CoUninitialize, DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET,
    DISPATCH_PROPERTYPUT, DISPPARAMS, EXCEPINFO, IDispatch,
};
use windows::Win32::System::Ole::{
    DISPID_PROPERTYPUT, SafeArrayAccessData, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{
    VAR_CHANGE_FLAGS, VARIANT, VT_ARRAY, VT_BOOL, VT_BSTR, VT_CY, VT_DATE, VT_DECIMAL, VT_I1,
    VT_I2, VT_I4, VT_I8, VT_INT, VT_R4, VT_R8, VT_UI1, VT_UI2, VT_UI4, VT_UI8, VT_UINT, VT_VARIANT,
    VariantChangeType,
};
use windows::core::{BSTR, GUID, HSTRING, w};
use yy_sheet::pivot::Key;
use yy_sheet::pivot::data::{Given, dated};
use yy_sheet::pivot::db::Ready;

/// 1 回に受け取る行の数。
pub(super) const STEP: i32 = 5_000;
/// 行・列・値の数の上限。
pub(super) const MAX_ROWS: usize = 5_000_000;
pub(super) const MAX_CELLS: usize = 60_000_000;
pub(super) const MAX_COLS: i32 = 16_384;

pub(super) type Res<T> = Result<T, String>;

fn call(o: &IDispatch, name: &str, how: DISPATCH_FLAGS, args: &[VARIANT]) -> Res<VARIANT> {
    let fail = |e: windows::core::Error| format!("{name}: {}", crate::util::describe_error(&e));
    // 引数は後ろから並べる
    let mut args: Vec<VARIANT> = args.iter().rev().cloned().collect();
    let wide = HSTRING::from(name);
    let mut id = 0;
    let mut put = DISPID_PROPERTYPUT;
    let mut p = DISPPARAMS {
        rgvarg: args.as_mut_ptr(),
        cArgs: args.len() as u32,
        ..DISPPARAMS::default()
    };
    if how == DISPATCH_PROPERTYPUT {
        (p.rgdispidNamedArgs, p.cNamedArgs) = (&mut put, 1);
    }
    let mut out = VARIANT::default();
    let mut x = EXCEPINFO::default();
    unsafe {
        let names = windows::core::PCWSTR(wide.as_ptr());
        o.GetIDsOfNames(&GUID::zeroed(), &names, 1, 0, &mut id)
            .map_err(fail)?;
        let r = o.Invoke(
            id,
            &GUID::zeroed(),
            0,
            how,
            &p,
            Some(&mut out),
            Some(&mut x),
            None,
        );
        let text = std::mem::ManuallyDrop::take(&mut x.bstrDescription).to_string();
        std::mem::ManuallyDrop::drop(&mut x.bstrSource);
        std::mem::ManuallyDrop::drop(&mut x.bstrHelpFile);
        match r {
            Ok(()) => Ok(out),
            Err(_) if !text.trim().is_empty() => Err(text.trim().to_owned()),
            Err(e) => Err(fail(e)),
        }
    }
}

fn get(o: &IDispatch, name: &str) -> Res<VARIANT> {
    call(o, name, DISPATCH_PROPERTYGET, &[])
}

fn put(o: &IDispatch, name: &str, v: impl Into<VARIANT>) -> Res<()> {
    call(o, name, DISPATCH_PROPERTYPUT, &[v.into()]).map(|_| ())
}

fn object(v: &VARIANT) -> Res<IDispatch> {
    IDispatch::try_from(v).map_err(|_| "データベースの答えを読めません".into())
}

fn make(id: windows::core::PCWSTR) -> Res<IDispatch> {
    unsafe { CLSIDFromProgID(id).and_then(|c| CoCreateInstance(&c, None, CLSCTX_INPROC_SERVER)) }
        .map_err(|_| "Windows のデータベースの部品（ADO）を使えません".into())
}

/// 数（通貨・10 進数も）。
fn number(v: &VARIANT) -> Option<f64> {
    let mut to = VARIANT::default();
    unsafe {
        VariantChangeType(&mut to, v, VAR_CHANGE_FLAGS(0), VT_R8).ok()?;
        Some(to.Anonymous.Anonymous.Anonymous.dblVal)
    }
}

/// SQL Server・Oracle を、組み込みのドライバーで読む関数（つなぐ相手・SQL・利用者の名前と合い言葉・途中の知らせ）。
pub type DbReadFn = fn(
    &yy_sheet::pivot::db::Server,
    &str,
    &(String, String),
    &dyn Fn(usize) -> bool,
) -> Result<Vec<Given>, String>;

static NATIVE: std::sync::OnceLock<DbReadFn> = std::sync::OnceLock::new();

pub(super) fn set_native(f: Option<DbReadFn>) {
    if let Some(f) = f {
        let _ = NATIVE.set(f);
    }
}

/// 1 つの値。
fn key(v: &VARIANT) -> Key {
    unsafe {
        let x = &v.Anonymous.Anonymous;
        match x.vt {
            VT_BSTR => {
                let t = (*x.Anonymous.bstrVal).to_string();
                if t.is_empty() {
                    Key::Blank
                } else {
                    Key::Text(t.into())
                }
            }
            VT_BOOL => Key::Bool(x.Anonymous.boolVal.as_bool()),
            VT_DATE => dated(x.Anonymous.date).unwrap_or_else(|| match BSTR::try_from(v) {
                Ok(t) => Key::Text(t.to_string().into()),
                Err(_) => Key::Blank,
            }),
            VT_I1 | VT_I2 | VT_I4 | VT_I8 | VT_INT | VT_UI1 | VT_UI2 | VT_UI4 | VT_UI8
            | VT_UINT | VT_R4 | VT_R8 | VT_CY | VT_DECIMAL => match number(v) {
                Some(n) if n.is_finite() => Key::Num(n),
                _ => Key::Blank,
            },
            _ => Key::Blank,
        }
    }
}

/// `GetRows` の答え（列 × 行）を足す。
fn add(v: &VARIANT, to: &mut [Given]) -> Res<usize> {
    const BAD: &str = "データベースの答えを読めません";
    unsafe {
        let x = &v.Anonymous.Anonymous;
        if x.vt.0 != VT_ARRAY.0 | VT_VARIANT.0 {
            return Err(BAD.into());
        }
        let a = x.Anonymous.parray;
        if a.is_null() || (*a).cDims != 2 {
            return Err(BAD.into());
        }
        let side = |d: u32| -> windows::core::Result<usize> {
            let n = i64::from(SafeArrayGetUBound(a, d)?) - i64::from(SafeArrayGetLBound(a, d)?);
            Ok(usize::try_from(n + 1).unwrap_or(0))
        };
        let (cols, rows) = (side(1).map_err(|_| BAD)?, side(2).map_err(|_| BAD)?);
        if cols != to.len() || rows == 0 {
            return Err(BAD.into());
        }
        let mut p = std::ptr::null_mut();
        SafeArrayAccessData(a, &mut p).map_err(|_| BAD)?;
        let all = std::slice::from_raw_parts(p.cast::<VARIANT>(), cols * rows);
        for row in all.chunks_exact(cols) {
            for (g, v) in to.iter_mut().zip(row) {
                g.keys.push(key(v));
            }
        }
        let _ = SafeArrayUnaccessData(a);
        Ok(rows)
    }
}

fn fetch(
    con: &IDispatch,
    r: &Ready,
    login: &(String, String),
    go: &dyn Fn(usize) -> bool,
) -> Res<Vec<Given>> {
    let text = |s: &str| VARIANT::from(s);
    put(con, "ConnectionTimeout", 15i32)?;
    put(con, "CommandTimeout", 300i32)?;
    // 読むだけ（対応しない相手は、この指定を無視する）
    let _ = put(con, "Mode", 1i32);
    let args = [text(&r.connection), text(&login.0), text(&login.1)];
    let n = if login.0.is_empty() { 1 } else { 3 };
    call(con, "Open", DISPATCH_METHOD, &args[..n])?;
    if !go(0) {
        return Err("中止しました".into());
    }
    let set = make(w!("ADODB.Recordset"))?;
    if r.connection.to_lowercase().contains("msdasql") {
        // ODBC への橋渡しは、手元に写してからでないと長い文字列を読めない
        put(&set, "CursorLocation", 3i32)?;
    }
    let args = [
        text(&r.sql),
        VARIANT::from(con.clone()),
        // 前に進むだけ・読むだけ・SQL
        VARIANT::from(0i32),
        VARIANT::from(1i32),
        VARIANT::from(1i32),
    ];
    call(&set, "Open", DISPATCH_METHOD, &args)?;
    let fields = object(&get(&set, "Fields")?)?;
    let n = i32::try_from(&get(&fields, "Count")?).unwrap_or(0);
    if !(1..=MAX_COLS).contains(&n) {
        return Err("列の数が多すぎるか、列がありません".into());
    }
    let mut out = Vec::new();
    for i in 0..n {
        let f = call(&fields, "Item", DISPATCH_PROPERTYGET, &[VARIANT::from(i)])?;
        let name = BSTR::try_from(&get(&object(&f)?, "Name")?).unwrap_or_default();
        out.push(Given {
            name: name.to_string(),
            keys: Vec::new(),
        });
    }
    let mut rows = 0;
    while !bool::try_from(&get(&set, "EOF")?).unwrap_or(true) {
        let got = call(&set, "GetRows", DISPATCH_METHOD, &[VARIANT::from(STEP)])?;
        rows += add(&got, &mut out)?;
        if rows > MAX_ROWS || rows * out.len() > MAX_CELLS {
            return Err("データが大きすぎます".into());
        }
        if !go(rows) {
            return Err("中止しました".into());
        }
    }
    let _ = call(&set, "Close", DISPATCH_METHOD, &[]);
    Ok(out)
}

/// つないで読む。`go` には読んだ行の数を渡し、`false` が返れば止める（別のスレッドで呼ぶこと）。
pub(super) fn read(
    r: &Ready,
    login: &(String, String),
    go: &dyn Fn(usize) -> bool,
) -> Res<Vec<Given>> {
    if let (Some(s), Some(f)) = (&r.native, NATIVE.get()) {
        return f(s, &r.sql, login, go);
    }
    if let Some(c) = r.odbc(&login.0, &login.1) {
        return super::odbc::read(&c, &r.sql, go);
    }
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| e.message())?;
    }
    let _com = Com;
    let con = make(w!("ADODB.Connection"))?;
    let out = fetch(&con, r, login, go);
    let _ = call(&con, "Close", DISPATCH_METHOD, &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::CY;
    use windows::Win32::System::Variant::VARENUM;

    fn of(vt: VARENUM, set: impl FnOnce(&mut VARIANT)) -> Key {
        let mut v = VARIANT::default();
        set(&mut v);
        unsafe { (*v.Anonymous.Anonymous).vt = vt };
        key(&v)
    }

    #[test]
    fn converts_values() {
        let day = |n: f64| {
            of(VT_DATE, |v| unsafe {
                (*v.Anonymous.Anonymous).Anonymous.date = n;
            })
        };
        assert_eq!(key(&VARIANT::from(-3i32)), Key::Num(-3.0));
        assert_eq!(key(&VARIANT::from(2.5f64)), Key::Num(2.5));
        assert_eq!(key(&VARIANT::from("a")), Key::Text("a".into()));
        assert_eq!(key(&VARIANT::from("")), Key::Blank);
        assert_eq!(key(&VARIANT::from(true)), Key::Bool(true));
        assert_eq!(key(&VARIANT::default()), Key::Blank);
        let money = of(VT_CY, |v| unsafe {
            (*v.Anonymous.Anonymous).Anonymous.cyVal = CY { int64: 3_005_000 };
        });
        assert_eq!(money, Key::Num(300.5));
        // 1900 年 1 月 1 日・2 月 28 日・3 月 1 日
        assert_eq!(day(2.0), Key::Date(1.0));
        assert_eq!(day(60.0), Key::Date(59.0));
        assert_eq!(day(61.0), Key::Date(61.0));
        assert_eq!(day(46_027.5), Key::Date(46_027.5));
        assert!(matches!(day(-1000.0), Key::Text(_)));
        // 時刻だけ
        assert_eq!(day(0.25), Key::Date(0.25));
    }

    /// `YY_DB` の Access のファイルの `売上 表` を読む。
    #[test]
    fn reads_a_database() {
        let Ok(p) = std::env::var("YY_DB") else {
            return;
        };
        let r = |sql: &str| Ready {
            connection: format!("Provider=Microsoft.ACE.OLEDB.12.0;Data Source=\"{p}\";"),
            sql: sql.into(),
            place: String::new(),
            login: None,
            native: None,
        };
        let no = Default::default();
        let l = read(&r("SELECT * FROM [売上 表]"), &no, &|_| true).unwrap();
        for g in &l {
            println!("{}: {:?}", g.name, g.keys);
        }
        assert_eq!((l.len(), l[0].keys.len()), (6, 6));
        let e = read(&r("SELECT * FROM ない"), &no, &|_| true).unwrap_err();
        println!("{e}");
        assert!(read(&r("SELECT 1"), &no, &|_| false).is_err());
    }

    /// `YY_DB_LIVE` に「つなぐ文字列;;SQL;;利用者;;パスワード」を改行で並べて、本物のサーバーから読む。
    #[test]
    fn reads_live_servers() {
        let Ok(all) = std::env::var("YY_DB_LIVE") else {
            return;
        };
        let mut bad = 0;
        for l in all.lines().filter(|l| !l.trim().is_empty()) {
            let p: Vec<&str> = l.split(";;").collect();
            let r = Ready {
                connection: p[0].into(),
                sql: p[1].into(),
                place: String::new(),
                login: None,
                native: None,
            };
            println!("## {}", p[0]);
            match read(&r, &(p[2].into(), p[3].into()), &|_| true) {
                Ok(l) => l.iter().for_each(|g| println!("{}: {:?}", g.name, g.keys)),
                Err(e) => {
                    bad += 1;
                    println!("!! {e}");
                }
            }
        }
        assert_eq!(bad, 0);
    }
}
