//! Programs that give way to everything else on the computer: the games and the encoders that make a video, and the
//! emulator that prepares shaders. They still use whatever nothing else wants.

use std::process::Command;

/// Linux's measure of it, from 0 for an ordinary program to 19. At this a program gets a tenth of what an
/// ordinary one that wants the same processor does.
#[cfg(unix)]
const NICE: libc::c_int = 10;

/// Has the command's program and all it starts give way. On Windows, that takes the place of the command's own
/// flags, and no console opens.
pub fn gives_way(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Between the two halves of starting a program only calls like this one are safe.
        unsafe {
            command.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, NICE);
                Ok(())
            })
        };
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW);
    }
}

/// The same for a game that runs already, started through Wine with `variable` set to `value`: whether it was found.
/// Wine starts programs of its own beside the first game, and these stay for games that are played later, so
/// they mustn't be started like that.
#[cfg(target_os = "linux")]
pub fn game_gives_way(exe: &str, variable: &str, value: &str) -> bool {
    let wanted = format!("{variable}={value}");
    let named = |pid: &std::path::Path| {
        // The system keeps the first fifteen letters of a program's name.
        let name = std::fs::read_to_string(pid.join("comm")).unwrap_or_default();
        !name.trim_end().is_empty() && exe.to_lowercase().starts_with(&name.trim_end().to_lowercase())
    };
    let with_it = |pid: &std::path::Path| {
        std::fs::read(pid.join("environ")).is_ok_and(|all| all.split(|&byte| byte == 0).any(|one| one == wanted.as_bytes()))
    };
    let Ok(all) = std::fs::read_dir("/proc") else { return false };
    let pids = all.flatten().map(|entry| entry.path()).filter(|pid| named(pid) && with_it(pid));
    let mut found = false;
    for threads in pids.filter_map(|pid| std::fs::read_dir(pid.join("task")).ok()) {
        for thread in threads.flatten().filter_map(|thread| thread.file_name().to_str()?.parse().ok()) {
            // One that it starts from now on is as its starter is.
            found |= unsafe { libc::setpriority(libc::PRIO_PROCESS, thread, NICE) } == 0;
        }
    }
    found
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_program_gives_way_from_its_start_or_once_it_is_found() {
        let nice = |pid: u32| unsafe { libc::getpriority(libc::PRIO_PROCESS, pid) };
        let started = |mark: &str, first: bool| {
            let mut command = Command::new("sleep");
            command.arg("60").env("PODRACE_TEST_MARK", mark);
            if first {
                gives_way(&mut command);
            }
            command.spawn().unwrap()
        };
        let mark = format!("{}:", std::process::id());
        let mut all = [started("another", true), started(&mark, false), started(&format!("{mark}1"), false)];
        let [low, found, other] = [0, 1, 2].map(|i| all[i].id());
        let before = nice(other);
        assert_eq!(nice(low), NICE);
        assert!(!game_gives_way("sleeper.exe", "PODRACE_TEST_MARK", "nobody"));
        assert!(!game_gives_way("other.exe", "PODRACE_TEST_MARK", &mark));
        assert!(game_gives_way("Sleeper.exe", "PODRACE_TEST_MARK", &mark));
        assert_eq!((nice(found), nice(other)), (NICE, before));
        for child in &mut all {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }
}
