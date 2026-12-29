//! The paths and working copies of a session: `fullPath`, `defaultOutput`, `defaultRenderOutput`, `assertDocumentOutput`,
//! `editableTarget` and `materializeWorkingCopy` of `core/office-sessions.mjs`.
//!
//! The user's own document is never written in place. A session that edits works on `<name>.easyhub-edit.<ext>` beside the
//! source (or on the `output` the caller named); a session that only reads opens the source itself and takes the working
//! copy when the first edit comes.
//!
//! `readComSavedCopy` (the live Office document saved to a copy and read as a package) lives in the snapshot module, where the
//! snapshot of a protected sheet needs it; it is re-exported here so open, create and the snapshot use one.

use std::path::Path;

use easyhub_fsio::{ReadProof, WriteProof};
use easyhub_js::{js_to_lowercase, nodepath};
use easyhub_office_base::write_note::WriteNote;
use easyhub_office_design::library::Environment;
use serde_json::Value;

use super::SessionHandle;
use super::registry::{Registry, lock};

pub use crate::snapshot::read_com_saved_copy;

/// The file name of a path and the folder it is in (`basename` and `dirname`).
fn split(path: &str) -> (String, String) {
    let location = Path::new(path);
    let name = location.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let folder = location.parent().map(|parent| parent.to_string_lossy().into_owned()).filter(|folder| !folder.is_empty()).unwrap_or_else(|| ".".to_owned());
    (folder, name)
}

/// `path.extname(name)` of a file name: from the last dot, none when the dot starts the name.
fn extension_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[dot..],
        _ => "",
    }
}

/// `join(folder, name)`.
pub(crate) fn join(folder: &str, name: &str) -> String {
    Path::new(folder).join(name).to_string_lossy().into_owned()
}

/// `dirname(path)`.
pub(crate) fn dirname(path: &str) -> String {
    split(path).0
}

/// `basename(path, extname(path))`.
pub(crate) fn stem(path: &str) -> String {
    let name = split(path).1;
    let extension = extension_of(&name).len();
    name[..name.len() - extension].to_owned()
}

/// `defaultOutput(source)`: `<name>.easyhub-edit.<ext>` beside the source.
/// Strips an existing `.easyhub-edit` / `.easyhub-edit-<n>` suffix so repeated edits never
/// produce chained `report.easyhub-edit.easyhub-edit.docx` names.
pub fn default_output(source: &str) -> String {
    let (folder, name) = split(source);
    let extension = extension_of(&name);
    let raw_stem = &name[..name.len() - extension.len()];
    let base_stem = strip_edit_suffix(raw_stem);
    join(&folder, &format!("{base_stem}.easyhub-edit{extension}"))
}

fn strip_edit_suffix(stem: &str) -> &str {
    if let Some(base) = stem.strip_suffix(".easyhub-edit") {
        return base;
    }
    if let Some((base, num)) = stem.rsplit_once(".easyhub-edit-")
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
    {
        return base;
    }
    stem
}

/// Picks a non-colliding working copy path beside `source` (`<name>.easyhub-edit.<ext>`, then
/// `<name>.easyhub-edit-2.<ext>`, ...) so repeated edits never overwrite existing user copies.
pub fn next_available_working_copy<P: ReadProof>(proof: &P, source: &str) -> String {
    let first = default_output(source);
    if !exists(proof, &first) && js_to_lowercase(&first) != js_to_lowercase(source) {
        return first;
    }
    let (folder, name) = split(source);
    let extension = extension_of(&name);
    let base_stem = strip_edit_suffix(&name[..name.len() - extension.len()]);
    for index in 2..=1_000usize {
        let candidate = join(&folder, &format!("{base_stem}.easyhub-edit-{index}{extension}"));
        if !exists(proof, &candidate) && js_to_lowercase(&candidate) != js_to_lowercase(source) {
            return candidate;
        }
    }
    first
}

/// `defaultRenderOutput(source)`: the preview keeps the source's extension (`stores.docx`, `stores.pdf` and `stores.xlsx` side by
/// side render to `stores.docx.easyhub-preview.pdf` and its siblings, and each render no longer overwrites the pages the last one
/// had been reviewed from).
pub fn default_render_output(source: &str) -> String {
    let (folder, name) = split(source);
    join(&folder, &format!("{name}.easyhub-preview.pdf"))
}

/// `exists(path)`: the file can be read.
pub fn exists<P: ReadProof>(proof: &P, path: &str) -> bool {
    easyhub_fsio::exists(proof, path).unwrap_or(false)
}

/// `assertDocumentOutput(output, source)`: several operations take a folder (split_pages, rendered page images), so a caller
/// naturally points output at one here too. Writing the document onto a directory fails deep in a copy with an OS error that
/// names neither the field nor the document: the answer says what output is for, and what to pass.
pub fn assert_document_output<P: ReadProof>(proof: &P, output: String, source: &str) -> Result<String, String> {
    let Ok(entry) = easyhub_fsio::metadata(proof, &output) else {
        return Ok(output);
    };
    if !entry.is_dir() {
        return Ok(output);
    }
    let suggestion = join(&output, &split(&default_output(source)).1);
    Err(format!("Office output is the file to write, not a folder: {output} is a directory. Pass a file path such as {suggestion}."))
}

/// `materializeWorkingCopy(session)`: a session opened for reading holds the user's own file. Before the first edit it takes the
/// working copy it would have had, so the edit lands beside the document instead of inside it. Answers the file the edit
/// writes.
pub fn materialize_working_copy<P: WriteProof>(
    proof: &P,
    note: &dyn WriteNote,
    env: &Environment,
    registry: &Registry,
    handle: &SessionHandle,
) -> Result<String, String> {
    let (reads_source, source, current) = {
        let session = lock(handle);
        (session.reads_source, session.source.clone(), session.target.clone())
    };
    if !reads_source {
        return Ok(current);
    }
    let target = next_available_working_copy(proof, &source);
    if js_to_lowercase(&target) == js_to_lowercase(&source) {
        return Err("portable editing requires an output path different from the source".to_owned());
    }
    easyhub_fsio::create_dir_all(proof, dirname(&target)).map_err(|error| error.to_string())?;
    note.note_write(Path::new(&target));
    easyhub_fsio::copy(proof, &source, &target).map_err(|error| error.to_string())?;
    registry.retarget(env, handle, target.clone());
    let mut session = lock(handle);
    session.reads_source = false;
    session.working_copy_created = true;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_working_copy_sits_beside_the_source_and_keeps_its_extension() {
        let source = Path::new("work").join("report.v2.docx").to_string_lossy().into_owned();
        assert_eq!(default_output(&source), Path::new("work").join("report.v2.easyhub-edit.docx").to_string_lossy());
        assert_eq!(default_render_output(&source), Path::new("work").join("report.v2.docx.easyhub-preview.pdf").to_string_lossy());
        assert_eq!(stem(&source), "report.v2");
        assert_eq!(dirname("report.docx"), ".");
    }

    #[test]
    fn a_path_is_required_and_a_relative_one_follows_the_call_folder() {
        assert_eq!(full_path("", "x"), Err("path is required".to_owned()));
        let base = std::env::temp_dir().to_string_lossy().into_owned();
        assert_eq!(full_path("a/b.docx", &base).expect("path"), nodepath::resolve_host(&[&base, "a/b.docx"]));
    }

    #[test]
    fn repeated_edits_allocate_distinct_copies_without_overwriting_user_copy() {
        let dir = tempfile::tempdir().unwrap();
        let proof = &easyhub_fsio::Unlaned;
        let src = dir.path().join("report.docx");
        let existing_copy = dir.path().join("report.easyhub-edit.docx");
        easyhub_fsio::write(proof, &src, b"orig").unwrap();
        easyhub_fsio::write(proof, &existing_copy, b"user-edited").unwrap();

        let next = next_available_working_copy(proof, &src.to_string_lossy());
        assert_eq!(next, dir.path().join("report.easyhub-edit-2.docx").to_string_lossy());
        // Repeated edit starting from report.easyhub-edit.docx does not chain .easyhub-edit.easyhub-edit.
        let chained = next_available_working_copy(proof, &existing_copy.to_string_lossy());
        assert_eq!(chained, dir.path().join("report.easyhub-edit-2.docx").to_string_lossy());
    }
}

/// `fullPath(path, cwd)`: an absolute path stays itself, a relative one is taken against the call's folder (the process's
/// when the call names none).
pub fn full_path(path: &str, cwd: &str) -> Result<String, String> {
    if path.is_empty() {
        return Err("path is required".to_owned());
    }
    Ok(nodepath::resolve_host(&[cwd, path]))
}
/// `editableTarget(args, cwd, source)`: the file an edit lands in. It is never the source itself.
pub fn editable_target<P: ReadProof>(proof: &P, args: &Value, cwd: &str, source: &str) -> Result<String, String> {
    let output = args.get("output").filter(|output| easyhub_office_base::values::truthy(output));
    let target = match output {
        Some(output) => assert_document_output(proof, full_path(&easyhub_js::value_to_string(output), cwd)?, source)?,
        None => default_output(source),
    };
    if js_to_lowercase(&target) == js_to_lowercase(source) {
        return Err("background/portable editing requires an output path different from the source".to_owned());
    }
    Ok(target)
}
