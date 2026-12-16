use std::fs::OpenOptions;
use std::io::{self, Read, Write};

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let file = OpenOptions::new().read(true).write(true).open(&args[1])?;
    if args[2] == "try" {
        if file.try_lock().is_ok() {
            println!("acquired");
        } else {
            println!("blocked");
        }
    } else {
        file.lock()?;
        println!("locked");
        io::stdout().flush()?;
        let mut b = [0];
        io::stdin().read_exact(&mut b)?;
    }
    Ok(())
}
