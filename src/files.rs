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

/// The tools of `reading`, and `edit_file` and `write_file`. By default those two ask.
///
/// Links that lead out of the folder are refused. That check comes before the file is used, so it doesn't hold
/// against another program that changes the folder at the same moment.
pub fn tools(folder: &str) -> Result<Vec<Tool>, String> {
    let root = fs::canonicalize(folder).map_err(|error| format!("{}: {}", folder, error))?;
    let (for_edit, for_write) = (root.clone(), root);
    let mut all = reading(folder)?;
    all.extend([
        Tool::write("edit_file", "Replaces one part of a text file. Read the file first.")
            .text("path", "The file")
            .text(
                "old",
                "The text to replace, exactly as it is in the file. It has to be there once, so give enough of it",
            )
            .text("new", "What to put there")
            .runs(move |input| {
                let file = inside(&for_edit, input.text("path"))?;
                let text = fs::read_to_string(&file).map_err(|error| error.to_string())?;
                let old = input.text("old");
                match if old.is_empty() { 0 } else { text.matches(old).count() } {
                    1 => {}
                    0 => return Err("the old text isn't in the file".to_string()),
                    count => return Err(format!("the old text is in the file {} times, so give more of it", count)),
                }
                fs::write(&file, text.replacen(old, input.text("new"), 1)).map_err(|error| error.to_string())?;
                Ok("edited".to_string())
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
    ]);
    Ok(all)
}

/// The files below a folder, by name, without links and what starts with a dot.
fn walk(folder: &Path, all: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = match fs::read_dir(folder) {
        Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
        Err(_) => return,
    };
    entries.sort();
    for path in entries {
        let is_hidden = path.file_name().map(|name| name.to_string_lossy().starts_with('.')).unwrap_or(true);
        let about = match fs::symlink_metadata(&path) {
            Ok(about) if !is_hidden && all.len() < 20_000 => about,
            _ => continue,
        };
        if about.is_dir() {
            walk(&path, all);
        } else if about.is_file() && about.len() < 2_000_000 {
            all.push(path);
        }
    }
}

/// `list_files`, `find_text` and `read_file`, which change nothing.
pub fn reading(folder: &str) -> Result<Vec<Tool>, String> {
    let root = fs::canonicalize(folder).map_err(|error| format!("{}: {}", folder, error))?;
    let (for_list, for_find, for_read) = (root.clone(), root.clone(), root);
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
        Tool::read(
            "find_text",
            "Finds a text in all files below a folder. Gives each line that has it, with its file and number.",
        )
        .text("text", "The text, exactly as written")
        .text("path", "The folder or file, or `.` for the top one")
        .runs(move |input| {
            let (text, folder) = (input.text("text"), inside(&for_find, input.text("path"))?);
            if text.is_empty() {
                return Err("give a text".to_string());
            }
            let mut files = Vec::new();
            if folder.is_file() {
                files.push(folder);
            } else if folder.is_dir() {
                walk(&folder, &mut files);
            } else {
                return Err("there is no such folder".to_string());
            }
            let mut found = Vec::new();
            for file in files.iter() {
                let content = match fs::read_to_string(file) {
                    Ok(content) => content,
                    Err(_) => continue,
                };
                let name = file.strip_prefix(&for_find).unwrap_or(file).to_string_lossy().to_string();
                let name = if cfg!(windows) { name.replace('\\', "/") } else { name };
                for (i, line) in content.lines().enumerate().filter(|(_, line)| line.contains(text)) {
                    let line: String = line.chars().take(200).collect();
                    found.push(format!("{}:{}: {}", name, i + 1, line));
                    if found.len() == 200 {
                        found.push("[there may be more]".to_string());
                        return Ok(found.join("\n"));
                    }
                }
            }
            Ok(if found.is_empty() { "nothing found".to_string() } else { found.join("\n") })
        }),
        Tool::read("read_file", "Gives a text file's content.")
            .text("path", "The file")
            .integer("from", "The first line to give, from 1. Leave it out to start at the top")
            .optional("from")
            .integer("lines", "How many lines to give. Leave it out for all")
            .optional("lines")
            .runs(move |input| {
                let file = inside(&for_read, input.text("path"))?;
                let text = fs::read_to_string(&file).map_err(|error| error.to_string())?;
                if input.get("from").is_none() && input.get("lines").is_none() {
                    return Ok(text);
                }
                let skipped = input.count("from").saturating_sub(1) as usize;
                let count = if input.get("lines").is_some() { input.count("lines") as usize } else { usize::MAX };
                Ok(text.lines().skip(skipped).take(count).collect::<Vec<_>>().join("\n"))
            }),
    ])
}
