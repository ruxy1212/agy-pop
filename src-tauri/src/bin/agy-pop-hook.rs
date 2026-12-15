use agy_pop_lib::hook::run_hook_cli;
use agy_pop_lib::hookcfg::{hook_exe_path, hooks_json_path, install_at, status_at, uninstall_at};

fn main() {
    let arg = std::env::args().nth(1);
    let code = match arg.as_deref() {
        Some("install") => run_install(),
        Some("uninstall") => run_uninstall(),
        Some("status") => run_status(),
        _ => run_hook_cli(arg),
    };
    std::process::exit(code);
}

fn run_install() -> i32 {
    match (hooks_json_path(), hook_exe_path()) {
        (Ok(hooks_path), Ok(exe)) => match install_at(&hooks_path, &exe) {
            Ok(rep) => {
                if rep.changed {
                    println!("Installed agy-pop hooks into {}", rep.hooks_path.display());
                } else {
                    println!("agy-pop hooks already up to date in {}", rep.hooks_path.display());
                }
                0
            }
            Err(e) => {
                eprintln!("install failed: {e}");
                1
            }
        },
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("install failed: {e}");
            1
        }
    }
}

fn run_uninstall() -> i32 {
    match hooks_json_path() {
        Ok(hooks_path) => match uninstall_at(&hooks_path) {
            Ok(rep) => {
                if rep.changed {
                    println!("Removed agy-pop hooks from {}", rep.hooks_path.display());
                } else {
                    println!("agy-pop hooks were not present in {}", rep.hooks_path.display());
                }
                0
            }
            Err(e) => {
                eprintln!("uninstall failed: {e}");
                1
            }
        },
        Err(e) => {
            eprintln!("uninstall failed: {e}");
            1
        }
    }
}

fn run_status() -> i32 {
    match (hooks_json_path(), hook_exe_path()) {
        (Ok(hooks_path), Ok(exe)) => match status_at(&hooks_path, &exe) {
            Ok(st) => {
                println!(
                    "hooks: {} | installed: {} | up_to_date: {}",
                    st.hooks_path.display(),
                    st.installed,
                    st.up_to_date
                );
                0
            }
            Err(e) => {
                eprintln!("status failed: {e}");
                1
            }
        },
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("status failed: {e}");
            1
        }
    }
}
