use std::path::Path;

fn main() {
    // rust-embed 는 컴파일 시점에 폴더가 있어야 한다. 프런트엔드를 아직 빌드하지 않았다면 안내 페이지를 둔다.
    let dist = Path::new("../../frontend/dist");
    if !dist.exists() {
        let _ = std::fs::create_dir_all(dist);
    }
    let index = dist.join("index.html");
    if !index.exists() {
        let _ = std::fs::write(
            &index,
            "<!doctype html><meta charset=\"utf-8\"><title>db-on-rust</title>\
             <body style=\"font-family:sans-serif;padding:2rem\"><h2>프런트엔드가 빌드되지 않았습니다</h2>\
             <p><code>cd frontend &amp;&amp; npm install &amp;&amp; npm run build</code> 후 다시 빌드하세요.</p></body>",
        );
    }
    println!("cargo:rerun-if-changed=../../frontend/dist");
}
