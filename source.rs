#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy},
    window::{Window, WindowAttributes},
};
use wry::{dpi::LogicalPosition, Rect, WebViewBuilder};
use zip::{write::FileOptions, CompressionMethod, ZipArchive, ZipWriter};

const DEFAULT_DL_DIR: &str = r"D:\SteamLibrary\steamapps\common\Dying Light";

#[derive(Deserialize)]
struct IpcRequest {
    action: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    pak_path: Option<String>,
    #[serde(default)]
    target_pak: Option<String>,
    #[serde(default)]
    content: Option<String>,
}
#[derive(Serialize, Clone, Debug)]
struct PakFile {
    name: String,
    path: String,
    size: u64,
}
#[derive(Serialize, Clone, Debug)]
struct ZipNode {
    name: String,
    path: String,
    is_dir: bool,
    children: Option<Vec<ZipNode>>,
}
#[derive(Serialize, Clone, Debug)]
struct StatePayload {
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    base_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paks: Option<Vec<PakFile>>,
}
#[derive(Serialize, Clone, Debug)]
struct PathSetResult {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    base_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paks: Option<Vec<PakFile>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}
#[derive(Serialize, Clone, Debug)]
struct FileResult {
    success: bool,
    message: String,
}
#[derive(Clone, Debug)]
enum UserEvent {
    State {
        state: StatePayload,
    },
    PathSet {
        result: PathSetResult,
    },
    PakList {
        nodes: Vec<ZipNode>,
        error: Option<String>,
    },
    FileContent {
        path: String,
        content: String,
        error: Option<String>,
    },
    ActionFinished {
        action: String,
        result: FileResult,
        source_pak: Option<String>,
    },
}
const HTML: &str = r##"
<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<title>Dying Light PAK Viewer</title>
<style>
    :root {
        --bg: #1e1e1e;
        --sidebar-bg: #252526;
        --editor-bg: #1e1e1e;
        --text: #d4d4d4;
        --border: #3c3c3c;
        --accent: #0e639c;
        --accent-hover: #1177bb;
        --hover: #2a2d2e;
        --selected: #094771;
        --folder: #dcb67a;
        --file: #519aba;
        --muted: #858585;
        --ok: #6a9955;
        --err: #f48771;
    }
    * { box-sizing: border-box; margin: 0; padding: 0; }
    html, body { height: 100%; overflow: hidden; }
    body {
        font-family: 'Segoe UI', Tahoma, sans-serif;
        background: var(--bg);
        color: var(--text);
        display: flex;
        height: 100vh;
        font-size: 13px;
        visibility: hidden;
    }
    body.loaded { visibility: visible; }

    #setup-screen {
        position: fixed;
        inset: 0;
        background: var(--bg);
        display: flex;
        align-items: center;
        justify-content: center;
        z-index: 100;
    }
    .setup-card {
        background: var(--sidebar-bg);
        padding: 28px;
        border-radius: 6px;
        max-width: 640px;
        width: 92%;
        border: 1px solid var(--border);
        box-shadow: 0 10px 30px rgba(0,0,0,0.4);
    }
    .setup-card h2 { font-size: 17px; margin-bottom: 10px; font-weight: 600; }
    .setup-card p { color: var(--muted); margin-bottom: 16px; font-size: 12px; }
    #game-path-input {
        width: 100%; padding: 8px 10px; background: var(--editor-bg); color: var(--text);
        border: 1px solid var(--border); border-radius: 3px; font-family: 'Consolas', monospace;
        font-size: 12px; margin-bottom: 12px;
    }
    .setup-actions { display: flex; gap: 8px; }
    #setup-status { font-size: 12px; color: var(--err); margin-top: 10px; }

    #pak-list-sidebar { width: 300px; background: var(--sidebar-bg); border-right: 1px solid var(--border); display: flex; flex-direction: column; }
    #pak-tree-sidebar { width: 320px; background: var(--sidebar-bg); border-right: 1px solid var(--border); display: flex; flex-direction: column; }
    #main { flex: 1; display: flex; flex-direction: column; min-width: 0; }

    .sidebar-header {
        padding: 10px 15px; border-bottom: 1px solid var(--border);
        font-size: 11px; text-transform: uppercase; color: var(--muted); font-weight: 600;
        display: flex; justify-content: space-between; align-items: center;
    }
    .sidebar-header button {
        background: transparent; color: var(--accent); border: 1px solid var(--accent);
        padding: 2px 6px; font-size: 10px; border-radius: 3px; cursor: pointer;
    }
    .sidebar-header button:hover { background: var(--accent); color: white; }

    .list-area { flex: 1; overflow-y: auto; padding: 6px 0; }
    .list-area::-webkit-scrollbar { width: 10px; }
    .list-area::-webkit-scrollbar-thumb { background: #444; border-radius: 5px; }

    .node {
        padding: 4px 10px 4px 5px; cursor: pointer; user-select: none;
        white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
        display: flex; align-items: center;
    }
    .node:hover { background: var(--hover); }
    .node.selected { background: var(--selected); }
    .node .icon { display: inline-block; width: 16px; text-align: center; margin-right: 5px; flex-shrink: 0; }
    .node .label { overflow: hidden; text-overflow: ellipsis; }

    .node.dragover { background: #2a4e6c; border: 1px dashed var(--accent); border-radius: 3px; }
    .node[draggable="true"] { cursor: grab; }
    .node[draggable="true"]:active { cursor: grabbing; }

    .children { display: none; }
    .children.open { display: block; }
    .arrow {
        display: inline-block; width: 12px; font-size: 10px;
        transition: transform 0.12s ease; color: var(--muted); flex-shrink: 0;
    }
    .arrow.open { transform: rotate(90deg); }

    #toolbar {
        padding: 8px 14px; background: var(--sidebar-bg); border-bottom: 1px solid var(--border);
        display: flex; align-items: center; gap: 10px;
    }
    #current-path { flex: 1; font-family: 'Consolas', monospace; color: var(--muted); font-size: 12px; }

    button {
        background: var(--accent); color: white; border: none; padding: 6px 14px;
        border-radius: 3px; cursor: pointer; font-size: 12px; font-family: inherit;
    }
    button:hover:not(:disabled) { background: var(--accent-hover); }
    button:disabled { opacity: 0.4; cursor: default; }
    button.secondary { background: #3a3d41; }
    button.secondary:hover:not(:disabled) { background: #4a4d51; }

    #editor-container { position: relative; flex: 1; min-height: 0; background: var(--editor-bg); overflow: hidden; }
    #highlight, #editor {
        position: absolute; top: 0; left: 0; width: 100%; height: 100%; padding: 12px; margin: 0; border: 0;
        box-sizing: border-box; font-family: 'Consolas', monospace; font-size: 13px; line-height: 1.55;
        white-space: pre; overflow-wrap: normal; tab-size: 4;
    }
    #highlight { overflow: hidden; pointer-events: none; color: var(--text); z-index: 0; }
    #editor { overflow: auto; color: transparent; caret-color: var(--text); background: transparent; resize: none; outline: none; z-index: 1; }
    #editor::selection { background: rgba(38, 79, 120, 0.55); color: transparent; }

    #highlight .str { color: #ce9178; }
    #highlight .num { color: #b5cea8; }
    #highlight .cm { color: #6a9955; font-style: italic; }
    #highlight .kw { color: #569cd6; }
    #highlight .bi { color: #dcdcaa; }

    #empty-state {
        position: absolute; inset: 0; display: flex; align-items: center; justify-content: center;
        flex-direction: column; gap: 8px; color: #555; font-size: 13px; z-index: 2;
    }
    #editor-container.empty #highlight, #editor-container.empty #editor { display: none; }
    #editor-container:not(.empty) #empty-state { display: none; }
</style>
</head>
<body>
    <div id="setup-screen">
        <div class="setup-card">
            <h2>Dying Light PAK Viewer</h2>
            <p>Specify the path to the game folder.</p>
            <input type="text" id="game-path-input" placeholder="D:\SteamLibrary\steamapps\common\Dying Light">
            <div class="setup-actions">
                <button id="save-path-btn">Continue</button>
            </div>
            <div id="setup-status"></div>
        </div>
    </div>

    <div id="pak-list-sidebar">
        <div class="sidebar-header">
            <span>Archives</span>
            <button id="change-folder-btn">Change Folder</button>
        </div>
        <div class="list-area" id="pak-list"></div>
    </div>

    <div id="pak-tree-sidebar">
        <div class="sidebar-header">Archive Contents</div>
        <div class="list-area" id="pak-tree"></div>
    </div>

    <div id="main">
        <div id="toolbar">
            <span id="current-path">No file selected</span>
            <button id="save-btn" disabled>Save</button>
        </div>
        <div id="editor-container" class="empty">
            <pre id="highlight" aria-hidden="true"></pre>
            <textarea id="editor" wrap="off" spellcheck="false" autocomplete="off" autocorrect="off"></textarea>
            <div id="empty-state">
                <div style="font-size:32px;opacity:0.4;">📦</div>
                <div>Select a file in the archive to read</div>
            </div>
        </div>
    </div>

    <script>
        const editor = document.getElementById('editor');
        const highlightEl = document.getElementById('highlight');
        const editorContainer = document.getElementById('editor-container');
        const currentPathEl = document.getElementById('current-path');
        const pakListEl = document.getElementById('pak-list');
        const pakTreeEl = document.getElementById('pak-tree');
        const saveBtn = document.getElementById('save-btn');

        let currentPak = null;
        let currentFilePath = null;
        let allPaks = [];
        let dirty = false;

        const KEYWORDS = new Set(['local','function','end','if','then','else','return','true','false','nil','for','while','do','in','and','or','not','break']);
        const BUILTINS = new Set(['print','pairs','ipairs','table','string','math','game','player','utils','Vector3']);

        function escHtml(s) {
            return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
        }
        function highlightCode(code) {
            if (code.length > 500000) return escHtml(code);
            let html = '';
            let i = 0;
            const n = code.length;
            while (i < n) {
                const c = code[i];
                if (c === '-' && code[i+1] === '-') {
                    let end = code.indexOf('\n', i);
                    if (end === -1) end = n;
                    html += '<span class="cm">' + escHtml(code.slice(i, end)) + '</span>';
                    i = end; continue;
                }
                if (c === '"' || c === "'") {
                    let j = i + 1;
                    while (j < n && code[j] !== c) { if (code[j] === '\\') j++; j++; }
                    html += '<span class="str">' + escHtml(code.slice(i, j + 1)) + '</span>';
                    i = j + 1; continue;
                }
                if ((c >= '0' && c <= '9')) {
                    let j = i;
                    while (j < n && /[0-9.]/.test(code[j])) j++;
                    html += '<span class="num">' + escHtml(code.slice(i, j)) + '</span>';
                    i = j; continue;
                }
                if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c === '_') {
                    let j = i;
                    while (j < n && /[a-zA-Z0-9_]/.test(code[j])) j++;
                    const w = code.slice(i, j);
                    if (KEYWORDS.has(w)) html += '<span class="kw">' + w + '</span>';
                    else if (BUILTINS.has(w)) html += '<span class="bi">' + w + '</span>';
                    else html += escHtml(w);
                    i = j; continue;
                }
                html += escHtml(c);
                i++;
            }
            return html;
        }
        function updateHighlight() {
            const st = editor.scrollTop, sl = editor.scrollLeft;
            highlightEl.innerHTML = highlightCode(editor.value) + '\n';
            highlightEl.scrollTop = st;
            highlightEl.scrollLeft = sl;
        }
        function syncScroll() {
            highlightEl.scrollTop = editor.scrollTop;
            highlightEl.scrollLeft = editor.scrollLeft;
        }
        editor.addEventListener('scroll', syncScroll);
        editor.addEventListener('input', () => {
            updateHighlight();
            if (!dirty) {
                dirty = true;
                saveBtn.disabled = false;
                document.title = '* Dying Light PAK Viewer';
            }
        });
        document.getElementById('save-path-btn').addEventListener('click', () => {
            const path = document.getElementById('game-path-input').value.trim();
            if (path) window.ipc.postMessage(JSON.stringify({ action: 'set_path', path }));
        });
        document.getElementById('change-folder-btn').addEventListener('click', () => {
            document.getElementById('setup-screen').style.display = 'flex';
        });
        saveBtn.addEventListener('click', () => {
            if (!currentPak || !currentFilePath) return;
            saveBtn.disabled = true;
            saveBtn.textContent = 'Saving...';
            window.ipc.postMessage(JSON.stringify({
                action: 'save_pak_file',
                pak_path: currentPak,
                path: currentFilePath,
                content: editor.value
            }));
        });
        window.onState = function(state) {
            document.body.classList.add('loaded');
            if (state.mode === 'viewer') {
                document.getElementById('setup-screen').style.display = 'none';
                document.getElementById('game-path-input').value = state.base_dir;
                allPaks = state.paks || [];
                renderPakList(allPaks);
            } else {
                document.getElementById('setup-screen').style.display = 'flex';
            }
        };
        window.onPathSet = function(result) {
            if (result.ok) {
                document.getElementById('setup-screen').style.display = 'none';
                document.getElementById('game-path-input').value = result.base_dir;
                allPaks = result.paks || [];
                renderPakList(allPaks);
                document.getElementById('setup-status').textContent = '';
            } else {
                document.getElementById('setup-status').textContent = result.error;
            }
        };
        function renderPakList(paks) {
            pakListEl.innerHTML = '';
            pakTreeEl.innerHTML = '';
            if (paks.length === 0) {
                pakListEl.innerHTML = '<div style="padding:10px;color:#666;">Archives not found</div>';
                return;
            }
            paks.forEach(pak => {
                const el = document.createElement('div');
                el.className = 'node';
                el.innerHTML = `<span class="icon">📦</span><span class="label">${escHtml(pak.name)}</span>`;
                el.title = pak.path;
                el.onclick = () => {
                    document.querySelectorAll('#pak-list .node').forEach(n => n.classList.remove('selected'));
                    el.classList.add('selected');
                    currentPak = pak.path;
                    currentFilePath = null;
                    editorContainer.classList.add('empty');
                    saveBtn.disabled = true;
                    dirty = false;
                    document.title = 'Dying Light PAK Viewer';
                    pakTreeEl.innerHTML = '<div style="padding:10px;color:#666;">Loading...</div>';
                    window.ipc.postMessage(JSON.stringify({ action: 'list_pak', path: pak.path }));
                };

                el.addEventListener('dragover', (e) => {
                    e.preventDefault();
                    if (pak.path !== currentPak) el.classList.add('dragover');
                });
                el.addEventListener('dragleave', () => {
                    el.classList.remove('dragover');
                });
                el.addEventListener('drop', (e) => {
                    e.preventDefault();
                    el.classList.remove('dragover');
                    const sourceFilePath = e.dataTransfer.getData('text/plain');
                    if (sourceFilePath && currentPak && pak.path !== currentPak) {
                        if(confirm(`Move this file to ${pak.name}?`)) {
                            pakTreeEl.innerHTML = '<div style="padding:10px;color:#666;">Moving file...</div>';
                            window.ipc.postMessage(JSON.stringify({
                                action: 'move_file',
                                pak_path: currentPak,
                                path: sourceFilePath,
                                target_pak: pak.path
                            }));
                        }
                    }
                });
                pakListEl.appendChild(el);
            });
        }
        function buildTree(nodes, parentEl, depth) {
            for (const node of nodes) {
                const el = document.createElement('div');
                el.className = 'node ' + (node.is_dir ? 'dir' : 'file');
                el.style.paddingLeft = (5 + depth * 14) + 'px';
                el.dataset.path = node.path;
                el.title = node.path;

                if (node.is_dir) {
                    const arrow = document.createElement('span');
                    arrow.className = 'arrow';
                    arrow.textContent = '▶';
                    el.appendChild(arrow);

                    const icon = document.createElement('span');
                    icon.className = 'icon';
                    icon.textContent = '📁';
                    el.appendChild(icon);

                    const label = document.createElement('span');
                    label.className = 'label';
                    label.textContent = node.name;
                    el.appendChild(label);

                    const children = document.createElement('div');
                    children.className = 'children';
                    el.addEventListener('click', (e) => {
                        e.stopPropagation();
                        children.classList.toggle('open');
                        arrow.classList.toggle('open');
                    });
                    parentEl.appendChild(el);
                    parentEl.appendChild(children);
                    buildTree(node.children || [], children, depth + 1);
                } else {
                    const spacer = document.createElement('span');
                    spacer.style.width = '12px';
                    spacer.style.display = 'inline-block';
                    el.appendChild(spacer);

                    const icon = document.createElement('span');
                    icon.className = 'icon';
                    icon.textContent = '📄';
                    el.appendChild(icon);

                    const label = document.createElement('span');
                    label.className = 'label';
                    label.textContent = node.name;
                    el.appendChild(label);

                    el.addEventListener('click', (e) => {
                        e.stopPropagation();
                        document.querySelectorAll('#pak-tree .node').forEach(n => n.classList.remove('selected'));
                        el.classList.add('selected');
                        currentFilePath = node.path;
                        dirty = false;
                        window.ipc.postMessage(JSON.stringify({ action: 'read_pak_file', pak_path: currentPak, path: node.path }));
                    });
                    el.draggable = true;
                    el.addEventListener('dragstart', (e) => {
                        e.dataTransfer.setData('text/plain', node.path);
                        e.dataTransfer.effectAllowed = 'move';
                    });

                    parentEl.appendChild(el);
                }
            }
        }
        window.onPakList = function(nodes, error) {
            if (error) {
                pakTreeEl.innerHTML = `<div style="padding:10px;color:#e74c3c;">Error: ${error}</div>`;
                return;
            }
            pakTreeEl.innerHTML = '';
            if (nodes.length === 0) {
                pakTreeEl.innerHTML = '<div style="padding:10px;color:#666;">Archive is empty</div>';
                return;
            }
            buildTree(nodes, pakTreeEl, 0);
        };
        window.onFileContent = function(path, content, error) {
            if (error) {
                alert('Failed to read file: ' + error);
                return;
            }
            currentPathEl.textContent = path;
            editor.value = content;
            editorContainer.classList.remove('empty');
            updateHighlight();
            saveBtn.disabled = true;
            saveBtn.textContent = 'Save';
            editor.focus();
            editor.selectionStart = editor.selectionEnd = 0;
            editor.scrollTop = 0;
            editor.scrollLeft = 0;
            syncScroll();
        };
        window.onActionFinished = function(action, result, sourcePak) {
            if (action === 'move_file') {
                if (result.success) {
                    alert('File moved successfully!');
                    if (sourcePak && currentPak === sourcePak) {
                        window.ipc.postMessage(JSON.stringify({ action: 'list_pak', path: currentPak }));
                        editorContainer.classList.add('empty');
                        currentPathEl.textContent = 'No file selected';
                        saveBtn.disabled = true;
                    }
                } else {
                    alert('Error moving file: ' + result.message);
                    window.ipc.postMessage(JSON.stringify({ action: 'list_pak', path: currentPak }));
                }
            } else if (action === 'save_pak_file') {
                saveBtn.disabled = false;
                saveBtn.textContent = 'Save';
                if (result.success) {
                    dirty = false;
                    document.title = 'Dying Light PAK Viewer';
                    alert('File successfully saved to archive!');
                } else {
                    alert('Error saving file: ' + result.message);
                }
            }
        };
        window.ipc.postMessage(JSON.stringify({ action: 'get_state' }));
        setTimeout(() => document.body.classList.add('loaded'), 3000);
    </script>
</body>
</html>
"##;

fn scan_paks_recursive(base: &Path, current: &Path, paks: &mut Vec<PakFile>) {
    if let Ok(entries) = fs::read_dir(current) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_dir() {
                scan_paks_recursive(base, &path, paks);
            } else if path.is_file() {
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                if ext == "pak" || ext == "data" {
                    let name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let rel_path = path
                        .strip_prefix(base)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    let display_name = if rel_path == name {
                        name
                    } else {
                        format!("{} ({})", name, rel_path)
                    };
                    paks.push(PakFile {
                        name: display_name,
                        path: path.to_string_lossy().to_string(),
                        size,
                    });
                }
            }
        }
    }
}
fn scan_paks(base_dir: &Path) -> Vec<PakFile> {
    let mut paks = Vec::new();
    scan_paks_recursive(base_dir, base_dir, &mut paks);
    paks.sort_by(|a, b| a.name.cmp(&b.name));
    paks
}
fn build_zip_tree(pak_path: &str) -> Result<Vec<ZipNode>, String> {
    let file = File::open(pak_path).map_err(|e| e.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Failed to open ZIP: {}", e))?;
    let mut map: HashMap<String, ZipNode> = HashMap::new();

    for i in 0..archive.len() {
        if let Ok(file) = archive.by_index(i) {
            let full_path = file
                .name()
                .replace('\\', "/")
                .trim_end_matches('/')
                .to_string();
            if full_path.is_empty() {
                continue;
            }
            let is_dir = file.is_dir();
            let parts: Vec<&str> = full_path.split('/').collect();
            let mut current_path = String::new();

            for (j, &part) in parts.iter().enumerate() {
                if !current_path.is_empty() {
                    current_path.push('/');
                }
                current_path.push_str(part);

                let is_last = j == parts.len() - 1;
                let node_is_dir = (is_last && is_dir) || !is_last;

                map.entry(current_path.clone())
                    .and_modify(|e| {
                        if node_is_dir {
                            e.is_dir = true;
                            e.children.get_or_insert_with(Vec::new);
                        }
                    })
                    .or_insert_with(|| ZipNode {
                        name: part.to_string(),
                        path: current_path.clone(),
                        is_dir: node_is_dir,
                        children: if node_is_dir { Some(Vec::new()) } else { None },
                    });
            }
        }
    }
    let mut root_nodes = Vec::new();
    let mut paths: Vec<String> = map.keys().cloned().collect();
    paths.sort_by(|a, b| b.len().cmp(&a.len()));

    for path in paths {
        if let Some(idx) = path.rfind('/') {
            let parent_path = &path[..idx];
            if map.contains_key(parent_path) {
                let node = map.remove(&path).unwrap();
                if let Some(parent) = map.get_mut(parent_path) {
                    if let Some(children) = &mut parent.children {
                        children.push(node);
                    }
                }
            }
        } else {
            let node = map.remove(&path).unwrap();
            root_nodes.push(node);
        }
    }
    fn sort_tree(nodes: &mut Vec<ZipNode>) {
        nodes.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        for node in nodes {
            if let Some(children) = &mut node.children {
                sort_tree(children);
            }
        }
    }
    sort_tree(&mut root_nodes);

    Ok(root_nodes)
}
fn read_zip_file(pak_path: &str, file_path: &str) -> Result<String, String> {
    let file = File::open(pak_path).map_err(|e| e.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut zfile = archive
        .by_name(file_path)
        .map_err(|_| "File not found in archive".to_string())?;
    let mut buffer = Vec::new();
    zfile.read_to_end(&mut buffer).map_err(|e| e.to_string())?;

    match String::from_utf8(buffer) {
        Ok(text) => Ok(text),
        Err(_) => Err("File is binary (not text)".to_string()),
    }
}
fn save_zip_file(pak_path: &str, file_path: &str, new_content: &[u8]) -> Result<(), String> {
    let file = File::open(pak_path).map_err(|e| e.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut buffer = Vec::new();
    {
        let mut writer = ZipWriter::new(Cursor::new(&mut buffer));
        let options = FileOptions::default().compression_method(CompressionMethod::Deflated);

        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            writer
                .start_file(entry.name(), options)
                .map_err(|e| e.to_string())?;

            if entry.name() == file_path {
                writer.write_all(new_content).map_err(|e| e.to_string())?;
            } else {
                let mut entry_buffer = Vec::new();
                entry
                    .read_to_end(&mut entry_buffer)
                    .map_err(|e| e.to_string())?;
                writer.write_all(&entry_buffer).map_err(|e| e.to_string())?;
            }
        }
        writer.finish().map_err(|e| e.to_string())?;
    }

    fs::write(pak_path, buffer).map_err(|e| e.to_string())?;
    Ok(())
}
fn move_file_between_paks(
    source_pak: &str,
    file_path: &str,
    target_pak: &str,
) -> Result<(), String> {
    if source_pak == target_pak {
        return Err("Cannot move file to the same archive".to_string());
    }
    let source_file = File::open(source_pak).map_err(|e| e.to_string())?;
    let mut source_zip = ZipArchive::new(source_file).map_err(|e| e.to_string())?;
    let mut buffer = Vec::new();
    {
        let mut zfile = source_zip
            .by_name(file_path)
            .map_err(|_| "Not found in source".to_string())?;
        zfile.read_to_end(&mut buffer).map_err(|e| e.to_string())?;
    }
    let target_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(target_pak)
        .map_err(|e| e.to_string())?;
    let mut target_zip = ZipWriter::new_append(target_file).map_err(|e| e.to_string())?;
    let options = FileOptions::default().compression_method(CompressionMethod::Deflated);
    target_zip
        .start_file(file_path, options)
        .map_err(|e| e.to_string())?;
    target_zip.write_all(&buffer).map_err(|e| e.to_string())?;
    target_zip.finish().map_err(|e| e.to_string())?;

    let mut new_source_buffer = Vec::new();
    {
        let source_file = File::open(source_pak).map_err(|e| e.to_string())?;
        let mut source_zip = ZipArchive::new(source_file).map_err(|e| e.to_string())?;
        let mut writer = ZipWriter::new(Cursor::new(&mut new_source_buffer));
        let options = FileOptions::default().compression_method(CompressionMethod::Deflated);

        for i in 0..source_zip.len() {
            let mut entry = source_zip.by_index(i).map_err(|e| e.to_string())?;
            if entry.name() == file_path {
                continue;
            }
            writer
                .start_file(entry.name(), options)
                .map_err(|e| e.to_string())?;
            let mut entry_buffer = Vec::new();
            entry
                .read_to_end(&mut entry_buffer)
                .map_err(|e| e.to_string())?;
            writer.write_all(&entry_buffer).map_err(|e| e.to_string())?;
        }
        writer.finish().map_err(|e| e.to_string())?;
    }
    fs::write(source_pak, new_source_buffer).map_err(|e| e.to_string())?;

    Ok(())
}
struct App {
    window: Option<Window>,
    webview: Option<wry::WebView>,
    proxy: EventLoopProxy<UserEvent>,
    shared: Arc<Mutex<Option<PathBuf>>>,
}
impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = WindowAttributes::default()
            .with_title("Dying Light PAK Viewer")
            .with_inner_size(winit::dpi::LogicalSize::new(1400.0, 800.0))
            .with_maximized(true);

        let window = match event_loop.create_window(attrs) {
            Ok(w) => w,
            Err(_e) => {
                std::process::exit(1);
            }
        };
        let size = window.inner_size();
        let proxy = self.proxy.clone();
        let shared = self.shared.clone();
        let webview_builder = WebViewBuilder::new()
            .with_html(HTML)
            .with_ipc_handler(move |req| {
                let payload = req.body();
                let data: IpcRequest = match serde_json::from_str(payload) {
                    Ok(d) => d,
                    Err(_) => return,
                };
                match data.action.as_str() {
                    "get_state" => {
                        let base = shared.lock().unwrap().clone();
                        if let Some(base_path) = base {
                            if base_path.is_dir() {
                                let paks = scan_paks(&base_path);
                                let _ = proxy.send_event(UserEvent::State {
                                    state: StatePayload {
                                        mode: "viewer".into(),
                                        base_dir: Some(base_path.to_string_lossy().to_string()),
                                        paks: Some(paks),
                                    },
                                });
                                return;
                            }
                        }
                        let _ = proxy.send_event(UserEvent::State {
                            state: StatePayload {
                                mode: "setup".into(),
                                base_dir: None,
                                paks: None,
                            },
                        });
                    }
                    "set_path" => {
                        let Some(input) = data.path else { return };
                        let base_path = PathBuf::from(input.trim());
                        if !base_path.is_dir() {
                            let _ = proxy.send_event(UserEvent::PathSet {
                                result: PathSetResult {
                                    ok: false,
                                    base_dir: None,
                                    paks: None,
                                    error: Some("Folder not found".into()),
                                },
                            });
                            return;
                        }
                        *shared.lock().unwrap() = Some(base_path.clone());
                        let paks = scan_paks(&base_path);
                        let _ = proxy.send_event(UserEvent::PathSet {
                            result: PathSetResult {
                                ok: true,
                                base_dir: Some(base_path.to_string_lossy().to_string()),
                                paks: Some(paks),
                                error: None,
                            },
                        });
                    }
                    "list_pak" => {
                        let Some(pak_path) = data.path else { return };
                        match build_zip_tree(&pak_path) {
                            Ok(nodes) => {
                                let _ = proxy.send_event(UserEvent::PakList { nodes, error: None });
                            }
                            Err(e) => {
                                let _ = proxy.send_event(UserEvent::PakList {
                                    nodes: vec![],
                                    error: Some(e),
                                });
                            }
                        }
                    }
                    "read_pak_file" => {
                        let (Some(pak_path), Some(file_path)) = (data.pak_path, data.path) else {
                            return;
                        };
                        match read_zip_file(&pak_path, &file_path) {
                            Ok(content) => {
                                let _ = proxy.send_event(UserEvent::FileContent {
                                    path: file_path,
                                    content,
                                    error: None,
                                });
                            }
                            Err(e) => {
                                let _ = proxy.send_event(UserEvent::FileContent {
                                    path: file_path,
                                    content: String::new(),
                                    error: Some(e),
                                });
                            }
                        }
                    }
                    "save_pak_file" => {
                        let (Some(pak_path), Some(file_path), Some(content)) =
                            (data.pak_path, data.path, data.content)
                        else {
                            return;
                        };
                        match save_zip_file(&pak_path, &file_path, content.as_bytes()) {
                            Ok(_) => {
                                let _ = proxy.send_event(UserEvent::ActionFinished {
                                    action: "save_pak_file".into(),
                                    result: FileResult {
                                        success: true,
                                        message: "OK".into(),
                                    },
                                    source_pak: None,
                                });
                            }
                            Err(e) => {
                                let _ = proxy.send_event(UserEvent::ActionFinished {
                                    action: "save_pak_file".into(),
                                    result: FileResult {
                                        success: false,
                                        message: e,
                                    },
                                    source_pak: None,
                                });
                            }
                        }
                    }
                    "move_file" => {
                        let (Some(source), Some(path), Some(target)) =
                            (data.pak_path, data.path, data.target_pak)
                        else {
                            return;
                        };
                        let source_clone = source.clone();
                        match move_file_between_paks(&source, &path, &target) {
                            Ok(_) => {
                                let _ = proxy.send_event(UserEvent::ActionFinished {
                                    action: "move_file".into(),
                                    result: FileResult {
                                        success: true,
                                        message: "OK".into(),
                                    },
                                    source_pak: Some(source_clone),
                                });
                            }
                            Err(e) => {
                                let _ = proxy.send_event(UserEvent::ActionFinished {
                                    action: "move_file".into(),
                                    result: FileResult {
                                        success: false,
                                        message: e,
                                    },
                                    source_pak: Some(source_clone),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            })
            .with_bounds(Rect {
                position: LogicalPosition::new(0, 0).into(),
                size: size.into(),
            });
        let webview = match webview_builder.build_as_child(&window) {
            Ok(w) => w,
            Err(_e) => {
                std::process::exit(1);
            }
        };
        self.window = Some(window);
        self.webview = Some(webview);
    }
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let Some(webview) = &self.webview {
                    let _ = webview.set_bounds(Rect {
                        position: LogicalPosition::new(0, 0).into(),
                        size: new_size.into(),
                    });
                }
            }
            _ => {}
        }
    }
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        let Some(webview) = &self.webview else { return };
        let js = match event {
            UserEvent::State { state } => {
                let json = serde_json::to_string(&state).unwrap_or_else(|_| "{}".into());
                format!("window.onState && window.onState({});", json)
            }
            UserEvent::PathSet { result } => {
                let json = serde_json::to_string(&result).unwrap_or_else(|_| "{}".into());
                format!("window.onPathSet && window.onPathSet({});", json)
            }
            UserEvent::PakList { nodes, error } => {
                let n = serde_json::to_string(&nodes).unwrap_or_else(|_| "[]".into());
                let e = serde_json::to_string(&error).unwrap_or_else(|_| "null".into());
                format!("window.onPakList && window.onPakList({}, {});", n, e)
            }
            UserEvent::FileContent {
                path,
                content,
                error,
            } => {
                let p = serde_json::to_string(&path).unwrap();
                let c = serde_json::to_string(&content).unwrap();
                let e = serde_json::to_string(&error).unwrap();
                format!(
                    "window.onFileContent && window.onFileContent({}, {}, {});",
                    p, c, e
                )
            }
            UserEvent::ActionFinished {
                action,
                result,
                source_pak,
            } => {
                let a = serde_json::to_string(&action).unwrap();
                let r = serde_json::to_string(&result).unwrap();
                let s = serde_json::to_string(&source_pak).unwrap();
                format!(
                    "window.onActionFinished && window.onActionFinished({}, {}, {});",
                    a, r, s
                )
            }
        };
        let _ = webview.evaluate_script(&js);
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let initial = if Path::new(DEFAULT_DL_DIR).is_dir() {
        Some(PathBuf::from(DEFAULT_DL_DIR))
    } else {
        None
    };
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut app = App {
        window: None,
        webview: None,
        proxy,
        shared: Arc::new(Mutex::new(initial)),
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}
