fn main() {
    let event_arg = std::env::args().nth(1);
    let code = agy_pop_lib::hook::run_hook_cli(event_arg);
    std::process::exit(code);
}
