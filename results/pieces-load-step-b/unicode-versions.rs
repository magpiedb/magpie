// every character: its code, is_alphanumeric, is_alphabetic, is_numeric, to_lowercase
fn main() {
    println!("version {:?}", char::UNICODE_VERSION);
    for c in '\0'..=char::MAX {
        let low: Vec<String> = c.to_lowercase().map(|l| format!("{:04X}", l as u32)).collect();
        println!("{:04X} {} {} {} {}", c as u32, c.is_alphanumeric() as u8, c.is_alphabetic() as u8, c.is_numeric() as u8, low.join("+"));
    }
}
