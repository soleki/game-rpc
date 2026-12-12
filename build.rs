fn main() {
    // Embed assets/game-rpc.ico into the exe so Explorer/taskbar show
    // our gamepad icon instead of the generic placeholder.
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/game-rpc.ico");
    if let Err(e) = res.compile() {
        panic!("winresource failed: {e:?}");
    }
    println!("cargo:rerun-if-changed=assets/game-rpc.ico");
    println!("cargo:rerun-if-changed=build.rs");
}
