// GB-7 R28: Rust CLI replacements for modules/framepack/create-video.py and encode-video.py.
// Dispatch by exe name (create-video*.exe / encode-video*.exe) or first arg "create-video" / "encode-video".
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::exit;

// ---------------- logging (logging.basicConfig(format='%(asctime)s %(levelname)s: %(message)s')) ----------------
fn ts() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    let secs = now.as_secs() as i64; let ms = now.subsec_millis();
    let off = local_offset_secs();
    let t = secs + off;
    let days = t.div_euclid(86400); let rem = t.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02},{:03}", y, m, d, rem / 3600, rem % 3600 / 60, rem % 60, ms)
}
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468; let era = z.div_euclid(146097); let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153; let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
#[cfg(windows)]
fn local_offset_secs() -> i64 {
    #[repr(C)] #[derive(Default)] struct St { y: u16, m: u16, dow: u16, d: u16, h: u16, mi: u16, s: u16, ms: u16 }
    #[repr(C)] #[derive(Default)] struct Tzi { bias: i32, sn: [u16; 32], sd: St, sb: i32, dn: [u16; 32], dd: St, db: i32 }
    extern "system" { fn GetTimeZoneInformation(t: *mut Tzi) -> u32; }
    let mut t = Tzi::default();
    let r = unsafe { GetTimeZoneInformation(&mut t) };
    let bias = t.bias + match r { 1 => t.sb, 2 => t.db, _ => 0 };
    -(bias as i64) * 60
}
#[cfg(not(windows))]
fn local_offset_secs() -> i64 { 0 }
fn log(level: &str, msg: &str) { eprintln!("{} {}: {}", ts(), level, msg); }

// ---------------- python repr ----------------
fn pyrepr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut o = String::new(); o.push(q);
    for c in s.chars() {
        match c { '\\' => o.push_str("\\\\"), '\n' => o.push_str("\\n"), '\r' => o.push_str("\\r"), '\t' => o.push_str("\\t"),
            c if c == q => { o.push('\\'); o.push(c); }
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => o.push_str(&format!("\\x{:02x}", c as u32)),
            c => o.push(c) }
    }
    o.push(q); o
}
fn pyrepr_float(f: f64) -> String {
    if f.is_nan() { return "nan".into(); } if f.is_infinite() { return if f > 0.0 { "inf".into() } else { "-inf".into() }; }
    let a = f.abs();
    if a != 0.0 && (a < 1e-4 || a >= 1e16) {
        let s = format!("{:e}", f); let (m, e) = s.split_once('e').unwrap(); let ei: i32 = e.parse().unwrap();
        format!("{}e{}{:02}", m, if ei < 0 { "-" } else { "+" }, ei.abs())
    } else { let s = format!("{}", f); if s.contains('.') { s } else { s + ".0" } }
}

// ---------------- argparse subset ----------------
#[derive(Clone)]
struct ArgDef { name: &'static str, required: bool, default: Option<&'static str>, kind: u8, store_true: bool, choices: Option<&'static [&'static str]>, help: &'static str }
// kind: 0 str, 1 int, 2 float
#[derive(Clone, Debug)]
enum Val { S(String), I(i64), F(f64), B(bool), N }
impl Val {
    fn repr(&self) -> String { match self { Val::S(s) => pyrepr_str(s), Val::I(i) => i.to_string(), Val::F(f) => pyrepr_float(*f), Val::B(b) => if *b { "True".into() } else { "False".into() }, Val::N => "None".into() } }
    fn s(&self) -> String { match self { Val::S(s) => s.clone(), _ => String::new() } }
    fn truthy(&self) -> bool { match self { Val::S(s) => !s.is_empty(), Val::N => false, Val::B(b) => *b, _ => true } }
}
fn metavar(d: &ArgDef) -> String { if d.store_true { String::new() } else if let Some(ch) = d.choices { format!(" {{{}}}", ch.join(",")) } else { format!(" {}", d.name.to_uppercase()) } }
fn wrap(text: &str, width: usize, indent: usize) -> String {
    let mut lines: Vec<String> = vec![]; let mut cur = String::new();
    for w in text.split(' ') { if cur.is_empty() { cur = w.to_string(); } else if cur.chars().count() + 1 + w.chars().count() <= width - if lines.is_empty() { 0 } else { indent } { cur.push(' '); cur.push_str(w); } else { lines.push(cur); cur = w.to_string(); } }
    lines.push(cur);
    lines.iter().enumerate().map(|(i, l)| if i == 0 { l.clone() } else { " ".repeat(indent) + l }).collect::<Vec<_>>().join("\n")
}
fn usage(prog: &str, defs: &[ArgDef]) -> String {
    let mut parts: Vec<String> = vec![format!("usage: {}", prog), "[-h]".into()];
    for d in defs { let s = format!("--{}{}", d.name, metavar(d)); parts.push(if d.required { s } else { format!("[{}]", s) }); }
    let ind = "usage: ".len() + prog.chars().count() + 1;
    wrap(&parts.join(" "), 80, ind)
}
fn usage_exit(prog: &str, _desc: &str, defs: &[ArgDef], msg: &str) -> ! {
    eprintln!("{}", usage(prog, defs));
    eprintln!("{}: error: {}", prog, msg);
    exit(2)
}
fn help_exit(prog: &str, desc: &str, defs: &[ArgDef]) -> ! {
    println!("{}", usage(prog, defs)); println!(); println!("{}", desc); println!(); println!("options:");
    let rows: Vec<(String, String)> = std::iter::once(("  -h, --help".to_string(), "show this help message and exit".to_string())).chain(defs.iter().map(|d| (format!("  --{}{}", d.name, metavar(d)), d.help.to_string()))).collect();
    let w = rows.iter().map(|r| r.0.chars().count()).max().unwrap_or(0);
    let hp = w + 2;
    for (a, h) in rows { if a.chars().count() + 2 <= hp && hp + h.len() <= 80 || a.chars().count() < hp { println!("{}{}{}", a, " ".repeat(hp - a.chars().count()), h); } else { println!("{}", a); println!("{}{}", " ".repeat(hp), h); } }
    exit(0)
}
static PROG_ENCODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn parse(prog: &str, desc: &str, defs: &[ArgDef], argv: &[String]) -> BTreeMap<String, Val> { let prog_is_encode = PROG_ENCODE.load(std::sync::atomic::Ordering::Relaxed); let _ = prog;
    let mut out: BTreeMap<String, Val> = BTreeMap::new();
    let mut seen: Vec<String> = vec![];
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        if a == "-h" || a == "--help" { help_exit(prog, desc, defs); }
        let (key, inline) = if let Some(r) = a.strip_prefix("--") { match r.split_once('=') { Some((k, v)) => (k.to_string(), Some(v.to_string())), None => (r.to_string(), None) } }
            else { usage_exit(prog, desc, defs, &format!("unrecognized arguments: {}", argv[i..].join(" "))); };
        let d = match defs.iter().find(|d| d.name == key.replace('-', "_")) { Some(d) => d, None => usage_exit(prog, desc, defs, &format!("unrecognized arguments: {}", a)) };
        let v = if d.store_true { Val::B(true) } else {
            let raw = match inline { Some(v) => v, None => { i += 1; if i >= argv.len() { usage_exit(prog, desc, defs, &format!("argument --{}: expected one argument", d.name)); } argv[i].clone() } };
            match d.kind {
                1 => match pyint(&raw) { Some(x) => Val::I(x), None => usage_exit(prog, desc, defs, &format!("argument --{}: invalid int value: {}", d.name, pyrepr_str(&raw))) },
                2 => match raw.trim().parse::<f64>() { Ok(x) => Val::F(x), Err(_) => usage_exit(prog, desc, defs, &format!("argument --{}: invalid float value: {}", d.name, pyrepr_str(&raw))) },
                _ => { if let Some(ch) = d.choices { if !ch.contains(&raw.as_str()) { usage_exit(prog, desc, defs, &format!("argument --{}: invalid choice: {} (choose from {})", d.name, pyrepr_str(&raw), ch.join(", "))); } } Val::S(raw) }
            }
        };
        out.insert(d.name.to_string(), v); seen.push(d.name.to_string());
        i += 1;
    }
    let missing: Vec<String> = defs.iter().filter(|d| d.required && !seen.contains(&d.name.to_string())).map(|d| format!("--{}", d.name)).collect();
    if !missing.is_empty() { usage_exit(prog, desc, defs, &format!("the following arguments are required: {}", missing.join(", "))); }
    for d in defs { if !out.contains_key(d.name) { let v = if d.store_true { Val::B(false) } else { match d.default { None => Val::N, Some(s) => match d.kind { 1 => Val::I(s.parse().unwrap()), 2 => Val::F(s.parse().unwrap()), _ => Val::S(s.to_string()) } } }; out.insert(d.name.to_string(), if d.name == "fps" && d.default == Some("30") && prog_is_encode { Val::I(30) } else { v }); } }
    out
}
fn pyint(s: &str) -> Option<i64> { let t = s.trim().replace('_', ""); t.parse::<i64>().ok() }
fn namespace(defs: &[ArgDef], v: &BTreeMap<String, Val>) -> String { format!("Namespace({})", defs.iter().map(|d| format!("{}={}", d.name, v[d.name].repr())).collect::<Vec<_>>().join(", ")) }

// ---------------- minimal HTTP/1.1 client (http only; https reported as unsupported) ----------------
struct Url { https: bool, host: String, port: u16, base: String }
fn parse_url(u: &str) -> Url {
    let (https, rest) = if let Some(r) = u.strip_prefix("https://") { (true, r) } else if let Some(r) = u.strip_prefix("http://") { (false, r) } else { (false, u) };
    let (hp, path) = match rest.find('/') { Some(i) => (&rest[..i], &rest[i..]), None => (rest, "") };
    let (host, port) = match hp.rsplit_once(':') { Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h.to_string(), p.parse().unwrap()), _ => (hp.to_string(), if https { 443 } else { 80 }) };
    Url { https, host, port, base: path.trim_end_matches('/').to_string() }
}
struct Resp { status: u16, reason: String, body: Vec<u8>, url: String }
fn b64(data: &[u8]) -> String { use base64::Engine; base64::engine::general_purpose::STANDARD.encode(data) }
fn http(method: &str, full: &str, body: Option<&str>, auth: Option<(&str, &str)>, timeout: Option<u64>) -> Result<Resp, String> {
    let u = parse_url(full);
    if u.https { return Err("https is not supported by the Rust framepack CLI".into()); }
    let path = { let p = &full[full.find("://").map(|i| i + 3).unwrap_or(0)..]; match p.find('/') { Some(i) => p[i..].to_string(), None => "/".to_string() } };
    let addr = format!("{}:{}", u.host, u.port);
    let mut s = match timeout { Some(t) => { let sa: std::net::SocketAddr = addr.parse().map_err(|e| format!("{}", e))?; TcpStream::connect_timeout(&sa, std::time::Duration::from_secs(t)).map_err(|e| e.to_string())? } None => TcpStream::connect(&addr).map_err(|e| e.to_string())? };
    if let Some(t) = timeout { let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(t))); }
    let mut req = format!("{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: python-requests/2.32\r\nAccept-Encoding: gzip, deflate\r\nAccept: */*\r\nConnection: close\r\n", method, path, if u.port == 80 { u.host.clone() } else { addr.clone() });
    if let Some((a, b)) = auth { req.push_str(&format!("Authorization: Basic {}\r\n", b64(format!("{}:{}", a, b).as_bytes()))); }
    if let Some(b) = body { req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len())); }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    if let Some(b) = body { s.write_all(b.as_bytes()).map_err(|e| e.to_string())?; }
    let mut raw = Vec::new(); s.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let sep = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("bad response")?;
    let head = String::from_utf8_lossy(&raw[..sep]).to_string();
    let mut lines = head.split("\r\n");
    let st = lines.next().unwrap_or(""); let mut it = st.splitn(3, ' '); let _ = it.next();
    let status: u16 = it.next().unwrap_or("0").parse().unwrap_or(0); let reason = it.next().unwrap_or("").to_string();
    let mut chunked = false; let mut gz = false;
    for l in lines { let ll = l.to_lowercase(); if ll.starts_with("transfer-encoding:") && ll.contains("chunked") { chunked = true; } }
    let mut body = raw[sep + 4..].to_vec();
    if chunked { let mut o = Vec::new(); let mut p = 0; loop { let e = match body[p..].windows(2).position(|w| w == b"\r\n") { Some(e) => e, None => break }; let n = usize::from_str_radix(String::from_utf8_lossy(&body[p..p + e]).trim().split(';').next().unwrap(), 16).unwrap_or(0); p += e + 2; if n == 0 { break; } o.extend_from_slice(&body[p..p + n]); p += n + 2; } body = o; }
    let _ = &mut gz;
    Ok(Resp { status, reason, body, url: full.to_string() })
}

// ---------------- JSON text in Python json.dumps style ----------------
fn jstr(s: &str) -> String { serde_json::to_string(s).unwrap() }
enum J { S(String), I(i64), F(f64), B(bool), Null }
fn jdump(v: &[(String, J)]) -> String {
    let mut o = String::from("{");
    for (i, (k, x)) in v.iter().enumerate() { if i > 0 { o.push_str(", "); } o.push_str(&jstr(k)); o.push_str(": ");
        o.push_str(&match x { J::S(s) => jstr(s), J::I(n) => n.to_string(), J::F(f) => py_json_float(*f), J::B(b) => if *b { "true".into() } else { "false".into() }, J::Null => "null".into() }); }
    o.push('}'); o
}
fn py_json_float(f: f64) -> String { if f.is_nan() { "NaN".into() } else if f.is_infinite() { if f > 0.0 { "Infinity".into() } else { "-Infinity".into() } } else { pyrepr_float(f) } }
// Python repr of parsed JSON (dict/list/str/num/bool/None)
fn pystr(v: &serde_json::Value) -> String { if let serde_json::Value::String(s) = v { s.clone() } else { pyjson_repr(v) } }
fn pyjson_repr(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "None".into(), serde_json::Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        serde_json::Value::Number(n) => n.to_string(), serde_json::Value::String(s) => pyrepr_str(s),
        serde_json::Value::Array(a) => format!("[{}]", a.iter().map(pyjson_repr).collect::<Vec<_>>().join(", ")),
        serde_json::Value::Object(m) => format!("{{{}}}", m.iter().map(|(k, x)| format!("{}: {}", pyrepr_str(k), pyjson_repr(x))).collect::<Vec<_>>().join(", ")),
    }
}

// ---------------- create-video ----------------
fn cv_defs() -> Vec<ArgDef> { vec![
    ArgDef { name: "init", required: true, default: None, kind: 0, store_true: false, choices: None, help: "init image" },
    ArgDef { name: "end", required: false, default: None, kind: 0, store_true: false, choices: None, help: "init image" },
    ArgDef { name: "prompt", required: false, default: Some(""), kind: 0, store_true: false, choices: None, help: "prompt text" },
    ArgDef { name: "sections", required: false, default: Some(""), kind: 0, store_true: false, choices: None, help: "per-section prompts" },
    ArgDef { name: "resolution", required: false, default: Some("640"), kind: 1, store_true: false, choices: None, help: "video resolution" },
    ArgDef { name: "duration", required: false, default: Some("4.0"), kind: 2, store_true: false, choices: None, help: "video duration" },
    ArgDef { name: "fps", required: false, default: Some("30"), kind: 1, store_true: false, choices: None, help: "video frames per second" },
    ArgDef { name: "seed", required: false, default: Some("-1"), kind: 1, store_true: false, choices: None, help: "random seed" },
    ArgDef { name: "enhance", required: false, default: None, kind: 0, store_true: true, choices: None, help: "enable prompt enhancer" },
    ArgDef { name: "teacache", required: false, default: None, kind: 0, store_true: true, choices: None, help: "enable teacache" },
    ArgDef { name: "steps", required: false, default: Some("25"), kind: 1, store_true: false, choices: None, help: "steps" },
    ArgDef { name: "scale", required: false, default: Some("1.0"), kind: 2, store_true: false, choices: None, help: "cfg scale" },
    ArgDef { name: "rescale", required: false, default: Some("0.0"), kind: 2, store_true: false, choices: None, help: "cfg rescale" },
    ArgDef { name: "distilled", required: false, default: Some("10.0"), kind: 2, store_true: false, choices: None, help: "cfg distilled" },
    ArgDef { name: "shift", required: false, default: Some("3.0"), kind: 2, store_true: false, choices: None, help: "sampler shift" },
    ArgDef { name: "variant", required: false, default: Some("bi-directional"), kind: 0, store_true: false, choices: Some(&["bi-directional", "forward-only"]), help: "model variant" },
] }
struct Sd { url: String, user: Option<String>, pass: Option<String> }
impl Sd {
    fn auth(&self) -> Option<(&str, &str)> { match (&self.user, &self.pass) { (Some(u), Some(p)) => Some((u.as_str(), p.as_str())), _ => None } }
    fn call(&self, method: &str, endpoint: &str, body: Option<&str>, timeout: Option<u64>) -> serde_json::Value {
        let full = format!("{}{}", self.url, endpoint);
        match http(method, &full, body, self.auth(), timeout) {
            Ok(r) => { if r.status != 200 { serde_json::json!({"error": r.status, "reason": r.reason, "url": r.url}) } else { serde_json::from_slice(&r.body).unwrap_or(serde_json::Value::Null) } }
            Err(e) => { eprintln!("Traceback (most recent call last):\nrequests.exceptions.ConnectionError: {}", e); exit(1) }
        }
    }
}
fn encode_image(f: &str) -> String {
    if !Path::new(f).exists() { log("ERROR", &format!("file not found: {}", f)); exit(1); }
    let img = match image::open(f) { Ok(i) => i, Err(e) => { eprintln!("PIL.UnidentifiedImageError: {}", e); exit(1) } };
    let rgb = img.to_rgb8();
    let mut buf: Vec<u8> = Vec::new();
    { let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 75); enc.encode_image(&rgb).unwrap(); }
    b64(&buf)
}
fn create_video(prog: &str, argv: &[String]) {
    let defs = cv_defs();
    let a = parse(prog, "api-framepack", &defs, argv);
    log("INFO", &format!("api-framepack: {}", namespace(&defs, &a)));
    let sd = Sd { url: std::env::var("SDAPI_URL").unwrap_or("http://127.0.0.1:7860".into()), user: std::env::var("SDAPI_USR").ok(), pass: std::env::var("SDAPI_PWD").ok() };
    let init = encode_image(&a["init"].s());
    let end = if a["end"].truthy() { J::S(encode_image(&a["end"].s())) } else { J::Null };
    let gi = |k: &str| if let Val::I(x) = a[k] { x } else { 0 };
    let gf = |k: &str| if let Val::F(x) = a[k] { x } else { 0.0 };
    let req = vec![
        ("variant".to_string(), J::S(a["variant"].s())), ("prompt".to_string(), J::S(a["prompt"].s())), ("section_prompt".to_string(), J::S(a["sections"].s())),
        ("init_image".to_string(), J::S(init)), ("end_image".to_string(), end),
        ("resolution".to_string(), J::I(gi("resolution"))), ("duration".to_string(), J::F(gf("duration"))), ("mp4_fps".to_string(), J::I(gi("fps"))),
        ("seed".to_string(), J::I(gi("seed"))), ("steps".to_string(), J::I(gi("steps"))), ("shift".to_string(), J::F(gf("shift"))),
        ("cfg_scale".to_string(), J::F(gf("scale"))), ("cfg_rescale".to_string(), J::F(gf("rescale"))), ("cfg_distilled".to_string(), J::F(gf("distilled"))),
        ("use_teacache".to_string(), J::B(a["teacache"].truthy())), ("vlm_enhance".to_string(), J::B(a["enhance"].truthy())),
    ];
    log("INFO", &format!("request: {}", namespace(&defs, &a)));
    let result = sd.call("POST", "/sdapi/v1/framepack", Some(&jdump(&req)), None);
    log("INFO", &format!("response: {}", pyjson_repr(&result)));
    let progress = sd.call("GET", "/sdapi/v1/progress?skip_current_image=true", None, Some(300));
    let task_id = progress.get("id").cloned().unwrap_or(serde_json::Value::Null);
    log("INFO", &format!("id: {}", pystr(&task_id)));
    log("INFO", &format!("progress: {}", pyjson_repr(&progress)));
    let mut outputs = serde_json::json!([]);
    let history = sd.call("GET", &format!("/sdapi/v1/history?id={}", pystr(&task_id)), None, Some(300));
    match history.as_array() { Some(arr) => { for ev in arr { log("INFO", &format!("history: {}", pyjson_repr(ev))); outputs = ev.get("outputs").cloned().unwrap_or(serde_json::json!([])); } } None => { eprintln!("TypeError: '{}' object is not iterable", "dict"); exit(1) } }
    log("INFO", &format!("outputs: {}", pyjson_repr(&outputs)));
}

// ---------------- safetensors ----------------
struct St { dtype: String, shape: Vec<usize>, data: Vec<u8>, meta: Option<serde_json::Map<String, serde_json::Value>> }
fn st_open(path: &str) -> Result<St, String> {
    let raw = std::fs::read(path).map_err(|e| format!("{}", e))?;
    if raw.len() < 8 { return Err("invalid safetensors".into()); }
    let n = u64::from_le_bytes(raw[..8].try_into().unwrap()) as usize;
    if raw.len() < 8 + n { return Err("invalid safetensors header".into()); }
    let hdr: serde_json::Value = serde_json::from_slice(&raw[8..8 + n]).map_err(|e| e.to_string())?;
    let meta = hdr.get("__metadata__").and_then(|m| m.as_object()).cloned();
    let t = hdr.get("frames").ok_or("KeyError: 'frames'")?;
    let dtype = t["dtype"].as_str().unwrap_or("").to_string();
    let shape: Vec<usize> = t["shape"].as_array().map(|a| a.iter().map(|x| x.as_u64().unwrap_or(0) as usize).collect()).unwrap_or_default();
    let off = t["data_offsets"].as_array().unwrap();
    let (b, e) = (off[0].as_u64().unwrap() as usize, off[1].as_u64().unwrap() as usize);
    let data = raw[8 + n + b..8 + n + e].to_vec();
    Ok(St { dtype, shape, data, meta })
}
// numpy/torch repr helpers
fn frames_u8(st: &St) -> Vec<u8> {
    match st.dtype.as_str() { "U8" => st.data.clone(), "I8" | "BOOL" => st.data.clone(),
        _ => { eprintln!("unsupported frames dtype {}", st.dtype); exit(1) } }
}
fn dtype_torch(d: &str) -> String { match d { "U8" => "torch.uint8", "I8" => "torch.int8", "I16" => "torch.int16", "I32" => "torch.int32", "I64" => "torch.int64", "F16" => "torch.float16", "BF16" => "torch.bfloat16", "F32" => "torch.float32", "F64" => "torch.float64", "BOOL" => "torch.bool", x => x }.to_string() }
fn ev_defs() -> Vec<ArgDef> { vec![
    ArgDef { name: "input", required: true, default: None, kind: 0, store_true: false, choices: None, help: "input safetensors" },
    ArgDef { name: "cv2", required: false, default: None, kind: 0, store_true: false, choices: None, help: "encode video file using cv2" },
    ArgDef { name: "tv", required: false, default: None, kind: 0, store_true: false, choices: None, help: "encode video file using torchvision" },
    ArgDef { name: "codec", required: false, default: Some("libx264"), kind: 0, store_true: false, choices: None, help: "specify video codec" },
    ArgDef { name: "export", required: false, default: None, kind: 0, store_true: false, choices: None, help: "export frames as images to folder" },
    ArgDef { name: "fps", required: false, default: Some("30"), kind: 0, store_true: false, choices: None, help: "frames-per-second" }, // default stays int 30 like python
] }
fn find_ffmpeg() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("GB7_FFMPEG") { return Some(PathBuf::from(p)); }
    if let Ok(exe) = std::env::current_exe() { let c = exe.parent().unwrap().join("ffmpeg.exe"); if c.exists() { return Some(c); } }
    if let Some(paths) = std::env::var_os("PATH") { for p in std::env::split_paths(&paths) { let c = p.join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" }); if c.exists() { return Some(c); } } }
    None
}
fn ff_encode(frames: &[u8], n: usize, w: usize, h: usize, fps: &str, out: &str, codec: &str, pix_in_bgr: bool) -> Result<(), String> {
    let ff = find_ffmpeg().ok_or("ffmpeg not found")?;
    let mut cmd = std::process::Command::new(ff);
    cmd.args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", if pix_in_bgr { "bgr24" } else { "rgb24" }, "-s", &format!("{}x{}", w, h), "-r", fps, "-i", "-", "-an", "-c:v", codec]);
    if codec == "libx264" { cmd.args(["-crf", "23", "-pix_fmt", "yuv420p"]); }
    cmd.arg(out).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
    let mut ch = cmd.spawn().map_err(|e| e.to_string())?;
    { let mut si = ch.stdin.take().unwrap(); si.write_all(&frames[..n * h * w * 3]).map_err(|e| e.to_string())?; }
    let o = ch.wait_with_output().map_err(|e| e.to_string())?;
    if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).to_string()); }
    Ok(())
}
fn encode_video(prog: &str, argv: &[String]) {
    let defs = ev_defs();
    let a = parse(prog, "framepack-cli", &defs, argv);
    log("INFO", &format!("framepack-cli: {}", namespace(&defs, &a)));
        let input = a["input"].s();
    let st = match st_open(&input) { Ok(s) => s, Err(e) => { eprintln!("safetensors error: {}", e); exit(1) } };
    if st.shape.len() != 4 { eprintln!("ValueError: not enough values to unpack (expected 4, got {})", st.shape.len()); exit(1); }
    let (n, h, w, c) = (st.shape[0], st.shape[1], st.shape[2], st.shape[3]);
    let frames = frames_u8(&st);
    let meta = match &st.meta { Some(m) => pyjson_repr(&serde_json::Value::Object(m.clone())), None => "None".into() };
    log("INFO", &format!("file: metadata={}", meta));
    log("INFO", &format!("tensor: frames={} shape=torch.Size([{}, {}, {}, {}]) dtype={} device=cpu", n, n, h, w, c, dtype_torch(&st.dtype)));
    let base = Path::new(&input).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let fnm = match base.rfind('.') { Some(i) if i > 0 => base[..i].to_string(), _ => base.clone() };
    let bgr = |i: usize| -> image::RgbImage { let mut im = image::RgbImage::new(w as u32, h as u32); for y in 0..h { for x in 0..w { let p = ((i * h + y) * w + x) * 3; im.put_pixel(x as u32, y as u32, image::Rgb([frames[p], frames[p + 1], frames[p + 2]]) /* frames are RGB; cv2 converts to BGR only for its own writer */); } } im };
    if a["export"].truthy() {
        let dir = a["export"].s();
        log("INFO", &format!("export: folder=\"{}\" prefix=\"{}\" frames={} width={} height={}", dir, fnm, n, w, h));
        let _ = std::fs::create_dir_all(&dir);
        for i in 0..n { let im = bgr(i); let p = Path::new(&dir).join(format!("{}-{:05}.jpg", fnm, i));
            let mut f = std::fs::File::create(&p).unwrap(); let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 95); enc.encode_image(&im).unwrap(); }
    }
    let fps = match &a["fps"] { Val::I(i) => i.to_string(), v => v.s() };
    if a["cv2"].truthy() {
        let out = a["cv2"].s();
        log("INFO", &format!("encode: file={} frames={} width={} height={} fps={} method=cv2", out, n, w, h, fps));
        // cv2 mp4v: MPEG-4 Part 2
        if let Err(e) = ff_encode(&frames, n, w, h, &fps, &out, "mpeg4", false) { log("ERROR", &format!("encode failed: {}", e)); exit(1); }
    }
    if a["tv"].truthy() {
        let out = a["tv"].s();
        log("INFO", &format!("encode: file={} frames={} width={} height={} fps={} method=tv ", out, n, w, h, fps));
        if let Err(e) = ff_encode(&frames, n, w, h, &fps, &out, &a["codec"].s(), false) { log("ERROR", &format!("encode failed: {}", e)); exit(1); }
    }
}
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let exe = Path::new(&args[0]).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (mode, rest, prog): (String, Vec<String>, String) = if exe.contains("create") { ("create".into(), args[1..].to_vec(), args[0].clone()) }
        else if exe.contains("encode") { ("encode".into(), args[1..].to_vec(), args[0].clone()) }
        else if args.len() > 1 && (args[1] == "create-video" || args[1] == "encode-video") { (if args[1] == "create-video" { "create".into() } else { "encode".into() }, args[2..].to_vec(), args[1].clone()) }
        else { eprintln!("usage: framepack-cli <create-video|encode-video> ..."); exit(2) };
    if mode == "encode" { PROG_ENCODE.store(true, std::sync::atomic::Ordering::Relaxed); }
    if mode == "create" { create_video(&prog, &rest); } else { encode_video(&prog, &rest); }
}
