//! Immutable local attachment snapshots shared by follow-ups and composer drafts.
use rpi_extcore::prompt::{self, PromptBlock, PromptContent};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use super::attachments::{Attachment, MAX_PROJECT_TOTAL, project_attachment};

const MAX_HEADER: usize = prompt::MAX_PROMPT_BYTES + 512 * 1024;

#[derive(Serialize, Deserialize)]
struct Header {
    text: String,
    blocks: Value,
    files: Vec<(String, usize)>,
}

pub(super) fn save(
    dir: &Path,
    prefix: &str,
    text: &str,
    attachments: &[Attachment],
) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let header = serde_json::to_vec(&Header {
        text: text.to_owned(),
        blocks: serde_json::to_value(
            attachments
                .iter()
                .map(|a| a.block.as_ref())
                .collect::<Vec<_>>(),
        )?,
        files: attachments
            .iter()
            .map(|a| (a.name.clone(), a.project_bytes()))
            .collect(),
    })?;
    if header.len() > MAX_HEADER {
        return Err(io::Error::other("attachment record too large"));
    }
    let mut file = tempfile::Builder::new().prefix(prefix).tempfile_in(dir)?;
    file.write_all(&(header.len() as u32).to_le_bytes())?;
    file.write_all(&header)?;
    // Keep binary files out of JSON and out of the project until actual submission.
    for item in attachments {
        if let Some(bytes) = &item.project_file {
            file.write_all(bytes)?;
        }
    }
    file.as_file().sync_all()?;
    let path = file.path().with_extension("pending");
    file.persist_noclobber(&path).map_err(|e| e.error)?;
    Ok(path)
}

pub(super) fn records(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|v| v == "pending")
        {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

pub(super) fn load(path: &Path) -> io::Result<(String, Vec<Attachment>)> {
    let invalid = || io::Error::other("invalid attachment record");
    let mut file = File::open(path)?;
    let mut len = [0; 4];
    file.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_HEADER {
        return Err(invalid());
    }
    let mut bytes = vec![0; len];
    file.read_exact(&mut bytes)?;
    let Header {
        text,
        blocks,
        files,
    } = serde_json::from_slice(&bytes)?;
    let mut attachments = Vec::new();
    if !files.is_empty() {
        let content = PromptContent::from_value(&blocks).map_err(|_| invalid())?;
        if files.len() != content.blocks().len() {
            return Err(invalid());
        }
        let mut remaining = MAX_PROJECT_TOTAL;
        for ((name, size), block) in files.into_iter().zip(content.blocks()) {
            let mut item = Attachment::inline(name, block.clone());
            if size > 0 {
                remaining = remaining.checked_sub(size).ok_or_else(invalid)?;
                let PromptBlock::Text { text } = block else {
                    return Err(invalid());
                };
                let (name, path) = project_attachment(text).ok_or_else(invalid)?;
                let mut bytes = vec![0; size];
                file.read_exact(&mut bytes)?;
                if name != item.name
                    || path.split('/').nth(1) != Some(&format!("{:x}", Sha256::digest(&bytes)))
                {
                    return Err(invalid());
                }
                item.project_file = Some(bytes.into());
            }
            attachments.push(item);
        }
    } else if blocks != serde_json::json!([]) || text.trim().is_empty() {
        return Err(invalid());
    }
    if file.read(&mut [0])? != 0 {
        return Err(invalid());
    }
    Ok((text, attachments))
}
