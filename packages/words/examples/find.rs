//! What is found in a picture, with the time it took: `cargo run --release --example find PICTURE.png`.

fn main() {
    let file = std::env::args().nth(1).expect("a PNG");
    let img = image::open(&file).expect("a picture").to_rgba8();
    let Some(languages) = yggdrasil_words::ready() else { return eprintln!("Tesseract or a language for it is not installed") };
    let gray = yggdrasil_words::gray_of_rgba(&img, img.width(), img.height(), u64::MAX);
    let since = std::time::Instant::now();
    let words = yggdrasil_words::find(gray, &languages, &|| true).unwrap();
    println!("{} words in {:.1} s\n{}", words.len(), since.elapsed().as_secs_f32(), yggdrasil_words::text_of(&words));
}
