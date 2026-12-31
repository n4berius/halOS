//! What an engine's log says about why it stopped, for someone who doesn't know Linux.

/// The last lines the engine wrote itself, without what podman says about its container: the events
/// for it and its volumes, and the names and ids its commands print. `name` is the container's.
pub fn own_words(log: &str, name: &str, lines: usize) -> String {
    let hex = |w: &str| w.len() == 64 && w.bytes().all(|b| b.is_ascii_hexdigit());
    let podman = |l: &str| {
        let mut words = l.split_whitespace();
        let (first, second, third) = (words.next(), words.next(), words.next());
        let thing = matches!(
            first,
            Some("container" | "volume" | "image" | "network" | "pod")
        );
        // Such as "container died 1e62... (image=...)" and "image pull 3533... ghcr.io/...".
        let event = thing && second.is_some() && third.is_some_and(hex);
        event || l == name || hex(l)
    };
    let mut own: Vec<&str> = log.lines().filter(|l| !podman(l)).collect();
    own.drain(..own.len().saturating_sub(lines));
    own.iter().map(|l| format!("{l}\n")).collect()
}

/// The line of the log that says why it stopped: the last one that isn't a detail of another or
/// only says that it ended.
pub fn reason(log: &str) -> Option<String> {
    let dull = |l: &str| {
        l.is_empty()
            || l.starts_with(char::is_whitespace)
            || l.contains("exited after")
            || l.contains("not starting")
            || l.starts_with("Error: ")
    };
    let line = log.lines().rev().find(|l| !dull(l))?;
    Some(line.chars().take(300).collect())
}

/// Why an add-on didn't start. Podman may have refused to start its container at all, and then
/// what it says is the only reason there is.
pub fn start_reason(log: &str) -> Option<String> {
    let last = log.lines().rev().find(|l| {
        !l.is_empty()
            && !l.starts_with(char::is_whitespace)
            && !l.contains("exited after")
            && !l.contains("not starting")
    })?;
    if last.starts_with("Error: ") {
        return Some(last.chars().take(300).collect());
    }
    reason(log)
}

/// Why the engine `name` stopped, from the last lines of its log: in plain words where halOS knows
/// them, else the engine's own.
pub fn stopped(name: &str, log: &str) -> Option<String> {
    // Only the last lines: older ones can be from the model tried before.
    let end = log.lines().rev().take(8);
    let kind = end
        .filter_map(|l| l.split_once("unknown model architecture: '"))
        .find_map(|(_, rest)| Some(rest.split_once('\'')?.0));
    if let Some(kind) = kind {
        return Some(format!(
            "This version of {name} can't run this kind of model ({kind}). Choose another model, or \
             try again after an engine update."
        ));
    }
    let said = reason(log)?;
    // What Loom says when it can't open a package means little by itself.
    let unopened = said.starts_with("flash_serve-loom: ") && said.contains("failed")
        || said.starts_with("loom: ") && said.contains("can't run here");
    if unopened {
        let help = if said.contains("RESOURCE_EXHAUSTED") {
            "ran out of memory opening this Loom package. Choose a smaller model, or make \
             conversations shorter in the engine's settings"
        } else if said.contains("select a preset") {
            "needs to be told which preset of this Loom package to use. Open the engine's page, \
             then Loom, and pick one under Preset"
        } else {
            "can't open this Loom package. Choose another model, or go back to the one that ran \
             before. To get it fixed, send the report from Logs to the package's maker"
        };
        return Some(format!("{name} {help}. Its last words: {said}"));
    }
    Some(format!("{name} stopped. Its last words: {said}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_podman_says_counts_when_an_add_on_never_started() {
        let refused =
            "old line from before\nError: lsetxattr /run/x.yml: operation not permitted\n";
        assert_eq!(
            start_reason(refused).unwrap(),
            "Error: lsetxattr /run/x.yml: operation not permitted"
        );
        let died = "Traceback:\n  File x\nValueError: bad setting\n";
        assert_eq!(start_reason(died).unwrap(), "ValueError: bad setting");
        assert_eq!(start_reason(""), None);
    }
}
