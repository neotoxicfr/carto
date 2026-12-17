//! `carto.conf` at the repository's root, committed with the code: what to leave out and what is called from
//! outside. One setting per line, `#` starts a comment:
//!
//! ```text
//! exclude third_party/
//! entry stage_*        # called by name at run time
//! macro EXPORT_API     # a C/C++ macro to read as blank
//! trace run.lcov       # names seen running (lcov, a profiler's output, a log): never dead
//! ```

use std::path::Path;

#[derive(Default)]
pub struct Config {
    pub exclude: Vec<String>,
    pub entries: Vec<String>,
    pub macros: Vec<String>,
    pub traces: Vec<String>,
}

impl Config {
    /// Whether `name` is an entry point the configuration names (`*` matches any run of characters).
    pub fn entry(&self, name: &str) -> bool {
        self.entries.iter().any(|p| glob(p, name))
    }
}

pub fn load(root: &Path) -> anyhow::Result<Config> {
    let path = root.join("carto.conf");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(Config::default());
    };
    parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
}

fn parse(text: &str) -> anyhow::Result<Config> {
    let mut c = Config::default();
    for (i, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let value = value.trim();
        if value.is_empty() || value.contains(char::is_whitespace) {
            anyhow::bail!("line {}: expected `{key} <one value>`", i + 1);
        }
        match key {
            "exclude" => c.exclude.push(value.to_owned()),
            "entry" => c.entries.push(value.to_owned()),
            "macro" => c.macros.push(value.to_owned()),
            "trace" => c.traces.push(value.to_owned()),
            _ => anyhow::bail!(
                "line {}: unknown setting `{key}` (exclude, entry, macro, trace)",
                i + 1
            ),
        }
    }
    Ok(c)
}

fn glob(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for p in middle {
        match rest.find(p) {
            Some(at) => rest = &rest[at + p.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_globs() {
        let c = parse(
            "# comment\nexclude vendor/\nentry stage_*  # by name\nentry *_hook\nentry main\n",
        )
        .unwrap();
        assert_eq!(c.exclude, ["vendor/"]);
        assert!(c.entry("stage_fetch") && c.entry("on_hook") && c.entry("main"));
        assert!(!c.entry("stage") && !c.entry("mainly") && !c.entry("hooks"));
        assert!(glob("a*b*c", "a1b2c") && !glob("a*b*c", "a1c"));
    }

    #[test]
    fn bad_lines_are_named() {
        let e = parse("exclude a/\nentri x\n").err().unwrap().to_string();
        assert!(e.contains("line 2") && e.contains("entri"), "{e}");
        assert!(parse("entry a b\n").is_err());
    }
}
