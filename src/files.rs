//! Tools for the files of one folder.

use std::fs;
use std::path::{Path, PathBuf};

use crate::tool::Tool;

/// The real path of something in the folder. `Err` if it, or a link on the way, leads out.
fn inside(root: &Path, path: &str) -> Result<PathBuf, String> {
    let path = Path::new(path);
    if path.is_absolute() {
        return Err("give a path relative to the folder".to_string());
    }
    let joined = root.join(path);
    // Something new has no real path yet, but its folder does.
    let real = match fs::canonicalize(&joined) {
        Ok(real) => real,
        Err(_) => {
            if fs::symlink_metadata(&joined).is_ok() {
                return Err("the path is a link that leads nowhere".to_string());
            }
            let name = joined.file_name().ok_or("the path has no file name".to_string())?;
            let parent = joined.parent().ok_or("the path has no folder".to_string())?;
            fs::canonicalize(parent).map_err(|error| format!("no such folder: {}", error))?.join(name)
        }
    };
    if real.starts_with(root) { Ok(real) } else { Err("the path leads out of the folder".to_string()) }
}

/// `list_files`, `read_file` and `write_file`. A policy can tell them apart, and by default writing asks.
///
/// Links that lead out of the folder are refused. That check comes before the file is used, so it doesn't hold
/// against another program that changes the folder at the same moment.
pub fn tools(folder: &str) -> Result<Vec<Tool>, String> {
    let root = fs::canonicalize(folder).map_err(|error| format!("{}: {}", folder, error))?;
    let (for_list, for_read, for_write) = (root.clone(), root.clone(), root);
    Ok(vec![
        Tool::read("list_files", "Lists a folder, one name a line. Folders end in a slash.")
            .text("path", "The folder, or `.` for the top one")
            .runs(move |input| {
                let folder = inside(&for_list, input.text("path"))?;
                let mut names = Vec::new();
                for entry in fs::read_dir(&folder).map_err(|error| error.to_string())? {
                    let entry = entry.map_err(|error| error.to_string())?;
                    let mut name = entry.file_name().to_string_lossy().to_string();
                    if entry.path().is_dir() {
                        name.push('/');
                    }
                    names.push(name);
                }
                names.sort();
                Ok(names.join("\n"))
            }),
        Tool::read("read_file", "Gives a text file's content.").text("path", "The file").runs(move |input| {
            let file = inside(&for_read, input.text("path"))?;
            fs::read_to_string(&file).map_err(|error| error.to_string())
        }),
        Tool::write("write_file", "Writes a whole text file, in place of what it had.")
            .text("path", "The file, in a folder that exists")
            .text("content", "All of its new content")
            .repeatable()
            .runs(move |input| {
                let file = inside(&for_write, input.text("path"))?;
                fs::write(&file, input.text("content")).map_err(|error| error.to_string())?;
                Ok("written".to_string())
            }),
    ])
}
