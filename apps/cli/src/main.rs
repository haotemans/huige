fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    if let Some(flag) = args.next() {
        huige_cli::run(&flag, args)
    } else {
        println!("{}", huige_cli::usage());
        Ok(())
    }
}
