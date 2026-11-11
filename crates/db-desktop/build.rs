//! Windows 실행 파일에 애플리케이션 아이콘(assets/app-icon.ico)을 리소스 ID 1 로 넣는다.
//! 아이콘을 바꾸려면 scripts/gen-app-icon.py 로 다시 생성한다.

fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/app-icon.ico", "1");
        res.set("ProductName", "db-on-rust");
        res.set("FileDescription", "db-on-rust");
        if let Err(e) = res.compile() {
            panic!("cannot embed the application icon: {e}");
        }
    }
}
