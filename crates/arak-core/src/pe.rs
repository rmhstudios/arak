//! Just enough of the Windows executable format: what a program imports, and
//! the name a DLL gives itself.

use std::path::Path;

/// A parsed view of a PE file's headers.
struct Pe<'a> {
    data: &'a [u8],
    directories: usize,
    x64: bool,
    sections: Vec<Section>,
}

struct Section {
    address: usize,
    size: usize,
    offset: usize,
}

fn u16_at(d: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?) as usize)
}
fn u32_at(d: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?) as usize)
}

impl<'a> Pe<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        if data.get(..2)? != b"MZ" {
            return None;
        }
        let pe = u32_at(data, 0x3c)?;
        if data.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        let count = u16_at(data, pe + 6)?;
        let optional_size = u16_at(data, pe + 20)?;
        let optional = pe + 24;
        let x64 = u16_at(data, optional)? == 0x20b;
        let directories = optional + if x64 { 112 } else { 96 };
        let sections = (0..count)
            .map(|i| {
                let s = optional + optional_size + 40 * i;
                Some(Section {
                    address: u32_at(data, s + 12)?,
                    size: u32_at(data, s + 8)?.max(u32_at(data, s + 16)?),
                    offset: u32_at(data, s + 20)?,
                })
            })
            .collect::<Option<_>>()?;
        Some(Self {
            data,
            directories,
            x64,
            sections,
        })
    }

    fn offset(&self, rva: usize) -> Option<usize> {
        self.sections
            .iter()
            .find(|s| rva >= s.address && rva < s.address + s.size)
            .map(|s| s.offset + rva - s.address)
    }

    fn directory(&self, index: usize) -> Option<usize> {
        u32_at(self.data, self.directories + index * 8).filter(|rva| *rva > 0)
    }

    fn string(&self, rva: usize) -> Option<&'a str> {
        let rest = self.data.get(self.offset(rva)?..)?;
        let end = rest.iter().take(260).position(|b| *b == 0)?;
        std::str::from_utf8(&rest[..end]).ok()
    }

    /// Lowercase names of the DLLs in the import and delay-import tables.
    fn imports(&self) -> Vec<String> {
        let mut names = Vec::new();
        // (directory, entry size, offset of the name's address)
        for (directory, stride, name_at) in [(1, 20, 12), (13, 32, 4)] {
            let Some(mut at) = self.directory(directory).and_then(|r| self.offset(r)) else {
                continue;
            };
            for _ in 0..1024 {
                match u32_at(self.data, at + name_at) {
                    Some(rva) if rva > 0 => {
                        if let Some(name) = self.string(rva) {
                            names.push(name.to_lowercase());
                        }
                    }
                    _ => break,
                }
                at += stride;
            }
        }
        names
    }
}

/// What a game's executable says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    pub x64: bool,
    pub imports: Vec<String>,
}

impl Program {
    /// DirectX 12 and no older Direct3D: a renderer without 12 cannot run it.
    pub fn needs_d3d12(&self) -> bool {
        let has = |dll: &str| self.imports.iter().any(|i| i == dll);
        has("d3d12.dll")
            && ![
                "d3d11.dll",
                "d3d10.dll",
                "d3d9.dll",
                "vulkan-1.dll",
                "opengl32.dll",
            ]
            .iter()
            .any(|d| has(d))
    }
}

/// Reads an executable, or `None` when the file is not one.
pub fn inspect(path: &Path) -> Option<Program> {
    // Headers and import names can sit anywhere, but games over 512 MB are
    // packed archives with a loader stub in front; the front is enough.
    use std::io::Read as _;
    let mut data = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(512 << 20)
        .read_to_end(&mut data)
        .ok()?;
    let pe = Pe::parse(&data)?;
    Some(Program {
        x64: pe.x64,
        imports: pe.imports(),
    })
}

pub fn is_windows_program(path: &Path) -> bool {
    use std::io::Read as _;
    let mut head = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(4096).read_to_end(&mut head))
        .is_ok()
        && u32_at(&head, 0x3c)
            .and_then(|pe| head.get(pe..pe + 4))
            .is_some_and(|sig| head.starts_with(b"MZ") && sig == b"PE\0\0")
}

/// `data` with the DLL's internal name replaced in place. Wine tells builtin
/// DLLs apart by this name, so a second copy needs one of its own. The new
/// name must fit in the old one's bytes.
pub fn rename_export(data: &[u8], name: &str) -> Option<Vec<u8>> {
    let pe = Pe::parse(data)?;
    let table = pe.offset(pe.directory(0)?)?;
    let at = pe.offset(u32_at(data, table + 12)?)?;
    let room = data.get(at..)?.iter().position(|b| *b == 0)?;
    if name.len() > room {
        return None;
    }
    let mut out = data.to_vec();
    out[at..at + room].fill(0);
    out[at..at + name.len()].copy_from_slice(name.as_bytes());
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal 64-bit PE with one section holding an import table and an
    /// export directory named `export`.
    pub fn sample(imports: &[&str], export: &str) -> Vec<u8> {
        const RVA: usize = 0x1000;
        const RAW: usize = 0x200;
        let mut body = vec![0u8; 0x600];
        let put = |b: &mut Vec<u8>, at: usize, v: usize| {
            b[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
        };
        let mut names = 0x200;
        for (i, dll) in imports.iter().enumerate() {
            put(&mut body, i * 20 + 12, RVA + names);
            body[names..names + dll.len()].copy_from_slice(dll.as_bytes());
            names += dll.len() + 1;
        }
        put(&mut body, 0x180 + 12, RVA + 0x500);
        body[0x500..0x500 + export.len()].copy_from_slice(export.as_bytes());

        let mut pe = vec![0u8; RAW];
        pe[..2].copy_from_slice(b"MZ");
        put(&mut pe, 0x3c, 0x40);
        pe[0x40..0x44].copy_from_slice(b"PE\0\0");
        pe[0x46] = 1;
        pe[0x54..0x56].copy_from_slice(&0xf0u16.to_le_bytes());
        let opt = 0x58;
        pe[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        put(&mut pe, opt + 112, RVA + 0x180);
        put(&mut pe, opt + 120, RVA);
        let s = opt + 0xf0;
        put(&mut pe, s + 8, 0x600);
        put(&mut pe, s + 12, RVA);
        put(&mut pe, s + 16, 0x600);
        put(&mut pe, s + 20, RAW);
        pe.extend(body);
        pe
    }

    #[test]
    fn reads_imports() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("game.exe");
        std::fs::write(&exe, sample(&["KERNEL32.dll", "d3d12.dll"], "x.dll")).unwrap();
        let program = inspect(&exe).unwrap();
        assert!(program.x64);
        assert_eq!(program.imports, ["kernel32.dll", "d3d12.dll"]);
        assert!(program.needs_d3d12());
        assert!(is_windows_program(&exe));
        std::fs::write(&exe, sample(&["d3d12.dll", "d3d11.dll"], "x.dll")).unwrap();
        assert!(!inspect(&exe).unwrap().needs_d3d12());
        std::fs::write(&exe, b"MZ but not really").unwrap();
        assert_eq!(inspect(&exe), None);
        assert!(!is_windows_program(&exe));
    }

    #[test]
    fn renames_exports() {
        let dll = sample(&[], "d3d12.dll");
        let renamed = rename_export(&dll, "apd12.dll").unwrap();
        assert_eq!(renamed.len(), dll.len());
        assert_eq!(dll.iter().zip(&renamed).filter(|(a, b)| a != b).count(), 2);
        assert_eq!(rename_export(&dll, "much-too-long.dll"), None);
        assert_eq!(rename_export(b"nope", "a"), None);
    }
}
