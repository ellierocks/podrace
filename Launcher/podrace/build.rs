//! Gives podrace.exe its icon and what Windows shows about it.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/podrace.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/podrace.ico");
        res.set("ProductName", "Podrace");
        res.set("FileDescription", "Podrace");
        res.compile().expect("couldn't compile podrace.exe's resources");
    }
}
