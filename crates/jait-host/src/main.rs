fn main() {
    if std::env::args().skip(1).any(|a| a == "--version" || a == "-V") {
        println!("jait-host {}", jait_host::VERSION);
    }
}
