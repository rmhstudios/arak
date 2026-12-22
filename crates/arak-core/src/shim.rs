//! `cabextract`, as far as winetricks uses it. Arak answers to that name when
//! started through the link in its tools folder.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;

#[derive(Debug, Default, PartialEq)]
struct Options {
    into: Option<PathBuf>,
    filter: Option<String>,
    lowercase: bool,
    flat: bool,
    list: bool,
    files: Vec<PathBuf>,
}

fn parse(args: &[String]) -> anyhow::Result<Options> {
    let mut o = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |inline: Option<&str>| {
            inline
                .map(str::to_owned)
                .or_else(|| args.next().cloned())
                .context("an option is missing its value")
        };
        match arg.as_str() {
            "--quiet" => {}
            "--lowercase" => o.lowercase = true,
            "--junk-paths" => o.flat = true,
            "--list" => o.list = true,
            "--version" => {
                println!("cabextract version 1.11 (arak)");
                std::process::exit(0);
            }
            a if a.starts_with("--directory") => {
                o.into = Some(value(a.strip_prefix("--directory="))?.into());
            }
            a if a.starts_with("--filter") => {
                o.filter = Some(value(a.strip_prefix("--filter="))?);
            }
            a if a.starts_with('-') && a.len() > 1 => {
                for (i, c) in a.char_indices().skip(1) {
                    let rest = Some(&a[i + 1..]).filter(|r| !r.is_empty());
                    match c {
                        'q' | 's' => {}
                        'L' => o.lowercase = true,
                        'j' => o.flat = true,
                        'l' => o.list = true,
                        'd' => {
                            o.into = Some(value(rest)?.into());
                            break;
                        }
                        'F' => {
                            o.filter = Some(value(rest)?);
                            break;
                        }
                        other => anyhow::bail!("cabextract: -{other} is not supported"),
                    }
                }
            }
            file => o.files.push(file.into()),
        }
    }
    Ok(o)
}

/// `*` and `?` wildcards, without case.
fn matches(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some(b'*'), _) => {
            matches(&pattern[1..], name) || (!name.is_empty() && matches(pattern, &name[1..]))
        }
        (Some(b'?'), Some(_)) => matches(&pattern[1..], &name[1..]),
        (Some(p), Some(n)) => p.eq_ignore_ascii_case(n) && matches(&pattern[1..], &name[1..]),
        _ => false,
    }
}

/// Runs the tool; returns its exit code.
pub fn cabextract(args: &[String]) -> i32 {
    match parse(args).and_then(|o| extract(&o)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("cabextract: {e:#}");
            1
        }
    }
}

fn extract(options: &Options) -> anyhow::Result<()> {
    let into = options.into.clone().unwrap_or_else(|| ".".into());
    for file in &options.files {
        let data = std::fs::read(file).with_context(|| file.display().to_string())?;
        // Self-extracting installers carry their cabinets behind a program.
        let mut found = false;
        let mut at = 0;
        while let Some(i) = find(&data[at..], b"MSCF\0\0\0\0") {
            let start = at + i;
            match cab::Cabinet::new(std::io::Cursor::new(&data[start..])) {
                Ok(cabinet) => {
                    found = true;
                    unpack(cabinet, options, &into)?;
                    let size = data
                        .get(start + 8..start + 12)
                        .map_or(4, |b| u32::from_le_bytes(b.try_into().expect("four bytes")));
                    at = start + (size as usize).max(4);
                }
                Err(_) => at = start + 4,
            }
            if at >= data.len() {
                break;
            }
        }
        anyhow::ensure!(found, "{}: no valid cabinets found", file.display());
    }
    Ok(())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn unpack(
    mut cabinet: cab::Cabinet<std::io::Cursor<&[u8]>>,
    options: &Options,
    into: &Path,
) -> anyhow::Result<()> {
    let names: Vec<String> = cabinet
        .folder_entries()
        .flat_map(|f| f.file_entries().map(|f| f.name().to_owned()))
        .collect();
    for name in names {
        let path = name.replace('\\', "/");
        let base = path.rsplit('/').next().unwrap_or(&path).to_owned();
        if let Some(filter) = &options.filter
            && !matches(filter.as_bytes(), path.as_bytes())
            && !matches(filter.as_bytes(), base.as_bytes())
        {
            continue;
        }
        if options.list {
            println!("{path}");
            continue;
        }
        let mut path = if options.flat { base } else { path };
        if options.lowercase {
            path = path.to_lowercase();
        }
        let dest = crate::paths::join_inside(into, &path)?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut data = Vec::new();
        cabinet.read_file(&name)?.read_to_end(&mut data)?;
        std::fs::write(dest, data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn options() {
        let o = parse(&args(&["-q", "-L", "-d", "/out", "-F*.ttf", "a.exe"])).unwrap();
        assert_eq!(o.into.as_deref(), Some(Path::new("/out")));
        assert_eq!(o.filter.as_deref(), Some("*.ttf"));
        assert!(o.lowercase && o.files.len() == 1);
        let o = parse(&args(&["--directory=/x", "-qF", "a?", "b"])).unwrap();
        assert_eq!(o.filter.as_deref(), Some("a?"));
        assert!(matches(b"*d3dx9*x86*", b"Aug2008_D3DX9_x86.cab"));
        assert!(!matches(b"*.dll", b"a.txt"));
    }

    #[test]
    fn unpacks_behind_a_program() {
        let dir = tempfile::tempdir().unwrap();
        let mut builder = cab::CabinetBuilder::new();
        let folder = builder.add_folder(cab::CompressionType::MsZip);
        folder.add_file("Sub\\Arial.TTF");
        folder.add_file("skip.txt");
        let mut cabinet = builder.build(std::io::Cursor::new(Vec::new())).unwrap();
        while let Some(mut file) = cabinet.next_file().unwrap() {
            file.write_all(b"font").unwrap();
        }
        let mut exe = b"MZ stub MSCF not a cabinet".to_vec();
        exe.extend(cabinet.finish().unwrap().into_inner());
        let source = dir.path().join("arial32.exe");
        std::fs::write(&source, exe).unwrap();
        let out = dir.path().join("out");
        let call = args(&[
            "-L",
            "-F",
            "*.ttf",
            "-d",
            out.to_str().unwrap(),
            source.to_str().unwrap(),
        ]);
        assert_eq!(cabextract(&call), 0);
        assert_eq!(std::fs::read(out.join("sub/arial.ttf")).unwrap(), b"font");
        assert!(!out.join("skip.txt").exists());
        assert_eq!(cabextract(&args(&["/nonexistent"])), 1);
    }
}
