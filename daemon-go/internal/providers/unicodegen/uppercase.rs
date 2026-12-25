use std::io::{self, Write};
fn main() {
    let mut out = io::BufWriter::new(io::stdout().lock());
    for n in 0..=0x10ffff {
        if let Some(c) = char::from_u32(n) {
            let upper: String = c.to_uppercase().collect();
            if upper != c.to_string() {
                write!(out, "{:x}", n).unwrap();
                for item in upper.chars() { write!(out, " {:x}", item as u32).unwrap(); }
                writeln!(out).unwrap();
            }
        }
    }
}
