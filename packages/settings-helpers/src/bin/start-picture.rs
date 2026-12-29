// start-picture: Settings > Appearance, the start button's own picture (see src/startpicture.rs)
fn main() {
    let argv: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    std::process::exit(settings_helpers::startpicture::main(&argv));
}
