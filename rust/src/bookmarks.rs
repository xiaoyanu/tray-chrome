use crate::data::{create_json_if_missing, is_http_url, read_json, update_json};
use html5ever::tokenizer::{
    states::RawKind, BufferQueue, CharacterTokens, DoctypeToken, EndTag, StartTag, TagToken, Token,
    TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    io,
    path::{Path, PathBuf},
};

pub(crate) const FILE_NAME: &str = "Bookmarks.chrome.json";
const BOOKMARK_BAR: &str = "bookmark_bar";
// Serde's JSON input limit counts both child arrays and objects.
const MAX_DEPTH: usize = 48;
const MAX_IMPORT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default = "unknown_date")]
    date_added: String,
    #[serde(flatten)]
    kind: Kind,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Kind {
    Folder {
        #[serde(default = "unknown_date")]
        date_modified: String,
        children: Vec<Entry>,
    },
    Url {
        url: String,
    },
}

fn unknown_date() -> String {
    "0".into()
}

impl Entry {
    fn new(name: String, url: Option<String>) -> Self {
        let kind = match url {
            Some(url) => Kind::Url { url },
            None => Kind::Folder {
                date_modified: unknown_date(),
                children: Vec::new(),
            },
        };
        Self {
            id: String::new(),
            name,
            date_added: unknown_date(),
            kind,
        }
    }

    fn children(&self) -> Option<&[Entry]> {
        match &self.kind {
            Kind::Folder { children, .. } => Some(children),
            Kind::Url { .. } => None,
        }
    }

    fn directory_mut(&mut self) -> Option<&mut Vec<Entry>> {
        match &mut self.kind {
            Kind::Folder { children, .. } => Some(children),
            Kind::Url { .. } => None,
        }
    }

    fn url(&self) -> Option<&str> {
        match &self.kind {
            Kind::Folder { .. } => None,
            Kind::Url { url } => Some(url),
        }
    }

    fn find(&self, id: &str) -> Option<&Self> {
        if self.id == id {
            Some(self)
        } else {
            self.children()?.iter().find_map(|child| child.find(id))
        }
    }

    fn has_url(&self, lower_url: &str) -> bool {
        if let Some(url) = self.url() {
            return url.to_lowercase() == lower_url;
        }
        self.children()
            .is_some_and(|children| children.iter().any(|child| child.has_url(lower_url)))
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut Self> {
        if self.id == id {
            Some(self)
        } else {
            self.directory_mut()?
                .iter_mut()
                .find_map(|child| child.find_mut(id))
        }
    }

    fn remove(&mut self, id: &str) -> Option<Self> {
        let children = self.directory_mut()?;
        if let Some(index) = children.iter().position(|child| child.id == id) {
            Some(children.remove(index))
        } else {
            children.iter_mut().find_map(|child| child.remove(id))
        }
    }

    fn ui(&self, query: &str) -> Option<Value> {
        let title_matches = query.is_empty() || self.name.to_lowercase().contains(query);
        if let Some(children) = self.children() {
            let children: Vec<_> = children
                .iter()
                .filter_map(|child| child.ui(query))
                .collect();
            if !title_matches && children.is_empty() {
                return None;
            }
            return Some(
                json!({"id": self.id, "name": self.name, "type": "folder", "children": children}),
            );
        }
        let url = self.url()?;
        (title_matches || url.to_lowercase().contains(query))
            .then(|| json!({"id": self.id, "name": self.name, "type": "url", "url": url}))
    }

    fn assign_ids(&mut self, next_id: &mut u64) -> io::Result<()> {
        *next_id = next_id
            .checked_add(1)
            .filter(|id| *id <= i64::MAX as u64)
            .ok_or_else(|| invalid("书签编号超出范围。"))?;
        self.id = next_id.to_string();
        if let Some(children) = self.directory_mut() {
            for child in children {
                child.assign_ids(next_id)?;
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Document {
    version: u32,
    roots: BTreeMap<String, Entry>,
    // Preserve stable IDs across delete/re-create so another open window cannot edit a new entry by mistake.
    #[serde(default)]
    next_id: u64,
}

impl Default for Document {
    fn default() -> Self {
        let mut roots = BTreeMap::new();
        for (index, key, title) in [
            (1, BOOKMARK_BAR, "书签栏"),
            (2, "other", "其他书签"),
            (3, "synced", "移动设备书签"),
        ] {
            let mut folder = Entry::new(title.into(), None);
            folder.id = index.to_string();
            roots.insert(key.into(), folder);
        }
        Self {
            version: 1,
            roots,
            next_id: 3,
        }
    }
}

impl Document {
    fn entries(&self) -> io::Result<Vec<&Entry>> {
        let Some(bar) = self.roots.get(BOOKMARK_BAR).and_then(Entry::children) else {
            return Err(invalid("书签文件缺少有效的 bookmark_bar。"));
        };
        let mut entries: Vec<_> = bar.iter().collect();
        for (key, root) in &self.roots {
            if key == BOOKMARK_BAR {
                continue;
            }
            if root
                .children()
                .ok_or_else(|| invalid("Chrome 根节点必须为文件夹。"))?
                .is_empty()
            {
                continue;
            }
            entries.push(root);
        }
        Ok(entries)
    }

    fn directory_mut(&mut self, parent: Option<&str>) -> io::Result<&mut Vec<Entry>> {
        let folder = match parent {
            Some(id) => self.roots.values_mut().find_map(|root| root.find_mut(id)),
            None => self.roots.get_mut(BOOKMARK_BAR),
        };
        folder
            .and_then(Entry::directory_mut)
            .ok_or_else(|| invalid("目标文件夹不存在。"))
    }

    fn validate(&self) -> io::Result<u64> {
        fn visit<'a>(
            entry: &'a Entry,
            depth: usize,
            used: &mut HashSet<&'a str>,
            max: &mut u64,
        ) -> io::Result<()> {
            if depth > MAX_DEPTH {
                return Err(invalid("书签文件夹嵌套过深。"));
            }
            if entry.id.is_empty() || !used.insert(&entry.id) {
                return Err(invalid(
                    "书签文件缺少节点编号，或存在重复编号。请通过导入功能复制数据。",
                ));
            }
            if let Ok(id) = entry.id.parse() {
                *max = (*max).max(id);
            }
            if let Some(children) = entry.children() {
                for child in children {
                    visit(child, depth + 1, used, max)?;
                }
            }
            Ok(())
        }

        self.entries()?;
        let mut used = HashSet::new();
        let mut maximum = self.next_id;
        for root in self.roots.values() {
            visit(root, 0, &mut used, &mut maximum)?;
        }
        Ok(maximum)
    }
}

pub(crate) fn config_path(root: &Path) -> io::Result<PathBuf> {
    let path = root.join(FILE_NAME);
    if !path.try_exists()? {
        create_json_if_missing(&path, &Document::default())?;
    }
    Ok(path)
}

pub(crate) fn handle(root: &Path, op: &str, args: &Value) -> io::Result<Value> {
    let path = root.join(FILE_NAME);
    match op {
        "list" | "search" => {
            let doc: Document = read_json(&path)?;
            doc.validate()?;
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            Ok(Value::Array(
                doc.entries()?
                    .into_iter()
                    .filter_map(|node| node.ui(&query))
                    .collect(),
            ))
        }
        "export_html" => {
            let doc: Document = read_json(&path)?;
            doc.validate()?;
            Ok(Value::String(export_html(doc.entries()?)))
        }
        "import_html" | "import_chrome" => {
            let (mut imported, skipped) = if op == "import_html" {
                import_html(required(args, "html")?)?
            } else {
                import_chrome(
                    args.get("document")
                        .ok_or_else(|| invalid("请选择 Chrome 书签文件。"))?,
                )?
            };
            let count = imported.iter().map(count_urls).sum::<usize>();
            if !imported.is_empty() {
                update_json(&path, |doc: &mut Document| {
                    doc.next_id = doc.validate()?;
                    for node in &mut imported {
                        node.assign_ids(&mut doc.next_id)?;
                    }
                    doc.directory_mut(parent(args)?)?.append(&mut imported);
                    doc.validate()?;
                    Ok(())
                })?;
            }
            Ok(json!({"imported":count,"skipped":skipped}))
        }
        "quick_add" | "add" | "edit" | "delete" | "move" => {
            update_json(&path, |doc: &mut Document| {
                doc.next_id = doc.validate()?;
                let result = change(doc, op, args)?;
                doc.validate()?;
                Ok(result)
            })
        }
        _ => Err(invalid("未知书签操作。")),
    }
}

fn change(doc: &mut Document, op: &str, args: &Value) -> io::Result<Value> {
    if matches!(op, "add" | "quick_add") {
        let url = read_url(args)?;
        if op == "quick_add" {
            let lower_url = url
                .as_ref()
                .ok_or_else(|| invalid("请填写书签网址。"))?
                .to_lowercase();
            if doc.roots.values().any(|root| root.has_url(&lower_url)) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "该页面已经在收藏夹中了！",
                ));
            }
        }
        let name = name(args)?;
        let target = parent(args)?;
        let mut entry = Entry::new(name, url);
        entry.assign_ids(&mut doc.next_id)?;
        let result = visible_entry(&entry)?;
        doc.directory_mut(target)?.push(entry);
        return Ok(result);
    }

    let id = required(args, "id")?;
    if doc.roots.values().any(|root| root.id == id) {
        return Err(invalid("请在导入后编辑根目录中的书签。"));
    }

    match op {
        "edit" => {
            let entry = doc
                .roots
                .values_mut()
                .find_map(|root| root.find_mut(id))
                .ok_or_else(|| invalid("书签不存在。"))?;
            if let Some(expected) = args.get("expected") {
                if expected["name"].as_str() != Some(&entry.name)
                    || expected["url"].as_str() != entry.url()
                {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "此书签已在别处修改，请关闭编辑框后重新打开。",
                    ));
                }
            }
            if let Some(url) = read_url(args)? {
                let Kind::Url { url: stored } = &mut entry.kind else {
                    return Err(invalid("文件夹没有网址。"));
                };
                *stored = url;
            }
            entry.name = name(args)?;
            visible_entry(entry)
        }
        "delete" => {
            if let Some(expected) = args.get("expected") {
                if doc
                    .roots
                    .values()
                    .find_map(|root| root.find(id)?.ui(""))
                    .as_ref()
                    != Some(expected)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "此书签或其内容已在别处修改，请刷新后重新删除。",
                    ));
                }
            }
            let deleted = doc.roots.values_mut().any(|root| root.remove(id).is_some());
            Ok(Value::Bool(deleted))
        }
        "move" => {
            let destination = parent(args)?;
            let node = doc
                .roots
                .values()
                .find_map(|root| root.find(id))
                .ok_or_else(|| invalid("书签不存在。"))?;
            if destination.is_some_and(|target| node.find(target).is_some()) {
                return Err(invalid("文件夹不能移入自身或子目录。"));
            }
            if doc
                .directory_mut(destination)?
                .iter()
                .any(|entry| entry.id == id)
            {
                return Ok(Value::Bool(false));
            }
            let entry = doc
                .roots
                .values_mut()
                .find_map(|root| root.remove(id))
                .ok_or_else(|| invalid("书签不存在。"))?;
            doc.directory_mut(destination)?.push(entry);
            Ok(Value::Bool(true))
        }
        _ => Err(invalid("未知书签操作。")),
    }
}

fn visible_entry(entry: &Entry) -> io::Result<Value> {
    entry.ui("").ok_or_else(|| invalid("书签内容无效。"))
}

fn required<'a>(args: &'a Value, field: &str) -> io::Result<&'a str> {
    args.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("缺少必要字段：{field}。")))
}

fn name(args: &Value) -> io::Result<String> {
    let name = required(args, "name")?.trim();
    if name.is_empty() {
        return Err(invalid("请输入名称。"));
    }
    if name.contains('\0') {
        return Err(invalid("名称含有无效字符。"));
    }
    Ok(name.to_owned())
}

fn parent(args: &Value) -> io::Result<Option<&str>> {
    match args.get("parent") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        _ => Err(invalid("目标文件夹编号无效。")),
    }
}

fn read_url(args: &Value) -> io::Result<Option<String>> {
    match args.get("url") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if is_http_url(value.trim()) => {
            Ok(Some(value.trim().to_owned()))
        }
        _ => Err(invalid("请输入有效的 HTTP 或 HTTPS 网址。")),
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn count_urls(entry: &Entry) -> usize {
    entry
        .children()
        .map_or(1, |children| children.iter().map(count_urls).sum())
}

fn import_chrome(document: &Value) -> io::Result<(Vec<Entry>, usize)> {
    let mut doc: Document = serde_json::from_value(document.clone())
        .map_err(|_| invalid("无效的 Chrome 书签文件。"))?;
    doc.entries()?;
    let mut bar = doc
        .roots
        .remove(BOOKMARK_BAR)
        .ok_or_else(|| invalid("书签文件缺少 bookmark_bar。"))?;
    let mut imported = std::mem::take(
        bar.directory_mut()
            .ok_or_else(|| invalid("无效的书签栏。"))?,
    );
    imported.extend(
        doc.roots
            .into_values()
            .filter(|node| node.children().is_some_and(|children| !children.is_empty())),
    );

    fn filter(nodes: &mut Vec<Entry>, skipped: &mut usize) {
        nodes.retain_mut(|entry| {
            if let Some(children) = entry.directory_mut() {
                filter(children, skipped);
                return true;
            }
            if entry.url().is_some_and(is_http_url) {
                true
            } else {
                *skipped += 1;
                false
            }
        });
    }

    let mut skipped = 0;
    filter(&mut imported, &mut skipped);
    if imported.is_empty() && skipped == 0 {
        return Err(invalid("文件中没有可导入的书签或文件夹。"));
    }
    Ok((imported, skipped))
}

fn export_html<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> String {
    fn write<'a>(output: &mut String, entries: impl IntoIterator<Item = &'a Entry>, depth: usize) {
        let indent = "    ".repeat(depth);
        for entry in entries {
            output.push_str(&indent);
            let title = escape_html(&entry.name);
            if let Some(children) = entry.children() {
                output.push_str(&format!("<DT><H3>{title}</H3>\n{indent}<DL><p>\n"));
                write(output, children, depth + 1);
                output.push_str(&format!("{indent}</DL><p>\n"));
            } else if let Some(url) = entry.url() {
                output.push_str(&format!(
                    "<DT><A HREF=\"{}\">{title}</A>\n",
                    escape_html(url)
                ));
            }
        }
    }
    let mut html = String::from(concat!(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n",
        "<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n",
        "<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n",
    ));
    write(&mut html, entries, 1);
    html.push_str("</DL><p>\n");
    html
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

enum Capture {
    Folder(String),
    Link { title: String, url: Option<String> },
}

#[derive(Default)]
struct HtmlBookmarks {
    layers: Vec<(Option<Entry>, Vec<Entry>)>,
    folder: Option<Entry>,
    capture: Option<Capture>,
    recognized: bool,
    too_deep: bool,
    skipped: usize,
    skip_text: bool,
}

impl HtmlBookmarks {
    fn add(&mut self, entry: Entry) {
        self.layers
            .last_mut()
            .expect("always has a root")
            .1
            .push(entry);
    }

    fn finish_folder(&mut self) {
        if let Some(folder) = self.folder.take() {
            self.add(folder);
        }
    }

    fn close_list(&mut self) {
        self.finish_folder();
        if self.layers.len() < 2 {
            return;
        }
        let (folder, entries) = self.layers.pop().expect("nested list exists");
        if let Some(mut folder) = folder {
            *folder.directory_mut().expect("list has folder parent") = entries;
            self.add(folder);
        } else {
            self.layers
                .last_mut()
                .expect("always has a root")
                .1
                .extend(entries);
        }
    }
}

struct HtmlSink(RefCell<HtmlBookmarks>);

impl TokenSink for HtmlSink {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut parser = self.0.borrow_mut();
        match token {
            DoctypeToken(doctype) => {
                parser.recognized |= doctype
                    .name
                    .is_some_and(|name| name.eq_ignore_ascii_case("NETSCAPE-Bookmark-file-1"));
            }
            CharacterTokens(characters) if !parser.skip_text => match &mut parser.capture {
                Some(Capture::Folder(title) | Capture::Link { title, .. }) => {
                    title.push_str(&characters)
                }
                None => {}
            },
            TagToken(tag) => match (tag.kind, tag.name.as_ref()) {
                (StartTag, "script" | "style") => {
                    parser.skip_text = true;
                    let kind = if &*tag.name == "script" {
                        RawKind::ScriptData
                    } else {
                        RawKind::Rawtext
                    };
                    return TokenSinkResult::RawData(kind);
                }
                (EndTag, "script" | "style") => parser.skip_text = false,
                (StartTag, "h3") => {
                    parser.finish_folder();
                    parser.capture = Some(Capture::Folder(String::new()));
                }
                (EndTag, "h3") if matches!(parser.capture, Some(Capture::Folder(_))) => {
                    let Some(Capture::Folder(title)) = parser.capture.take() else {
                        unreachable!()
                    };
                    parser.folder = Some(Entry::new(title.trim().to_owned(), None));
                }
                (StartTag, "a") => {
                    parser.finish_folder();
                    let url = tag
                        .attrs
                        .iter()
                        .find(|attribute| &*attribute.name.local == "href")
                        .map(|attribute| attribute.value.trim().to_owned());
                    parser.capture = Some(Capture::Link {
                        title: String::new(),
                        url,
                    });
                }
                (EndTag, "a") if matches!(parser.capture, Some(Capture::Link { .. })) => {
                    let Some(Capture::Link { title, url }) = parser.capture.take() else {
                        unreachable!()
                    };
                    if let Some(url) = url.filter(|value| is_http_url(value)) {
                        parser.add(Entry::new(title.trim().to_owned(), Some(url)));
                    } else {
                        parser.skipped += 1;
                    }
                }
                (StartTag, "dl") => {
                    parser.recognized = true;
                    if parser.layers.len() > MAX_DEPTH {
                        parser.too_deep = true;
                    } else {
                        let folder = parser.folder.take();
                        parser.layers.push((folder, Vec::new()));
                    }
                }
                (EndTag, "dl") => parser.close_list(),
                _ => {}
            },
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn import_html(html: &str) -> io::Result<(Vec<Entry>, usize)> {
    if html.len() > MAX_IMPORT_BYTES {
        return Err(invalid("书签 HTML 文件过大。"));
    }
    let input = BufferQueue::default();
    input.push_back(html.into());
    let parser = HtmlBookmarks {
        layers: vec![(None, Vec::new())],
        ..Default::default()
    };
    let tokenizer = Tokenizer::new(HtmlSink(RefCell::new(parser)), TokenizerOpts::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    let mut parser = tokenizer.sink.0.into_inner();
    if !parser.recognized {
        return Err(invalid("请选择浏览器导出的 HTML 书签文件。"));
    }
    if parser.too_deep {
        return Err(invalid("书签文件夹嵌套过深。"));
    }
    parser.finish_folder();
    while parser.layers.len() > 1 {
        parser.close_list();
    }
    let (_, entries) = parser.layers.pop().expect("always has a root");
    if entries.is_empty() && parser.skipped == 0 {
        return Err(invalid("HTML 文件中没有可导入的书签或文件夹。"));
    }
    Ok((entries, parser.skipped))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_edit_preserves_a_newer_bookmark() {
        let mut doc = Document::default();
        let added = change(
            &mut doc,
            "add",
            &json!({"name":"Original", "url":"https://example.test/"}),
        )
        .unwrap();
        let id = &added["id"];
        let expected = json!({"name":"Original", "url":"https://example.test/"});
        change(
            &mut doc,
            "edit",
            &json!({"id":id, "expected":expected, "name":"Newer"}),
        )
        .unwrap();
        let stale = change(
            &mut doc,
            "edit",
            &json!({
                "id":id, "expected":expected, "name":"Draft", "url":"https://other.test/"
            }),
        );
        assert!(stale.is_err());
        assert!(change(&mut doc, "delete", &json!({"id":id, "expected":added})).is_err());
        let entry = doc
            .roots
            .values()
            .find_map(|root| root.find(id.as_str().unwrap()))
            .unwrap();
        assert_eq!(entry.name, "Newer");
        assert_eq!(entry.url(), Some("https://example.test/"));
    }

    #[test]
    fn html_round_trip_retains_nested_folders_and_decodes_entities() {
        let source = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<DL><p>
    <DT><H3 ADD_DATE="23">研发 &amp; caf&eacute;</H3>
    <DL><p>
        <DT><H3>文档 &#x1f680;</H3>
        <DL><p>
            <DT><A hReF='https://example.test/a?q=1&amp;x=2'>Help &lt; <b>guide</b> &copy;</A>
        </DL><p>
        <DT><A HREF="javascript:alert(1)">Skip</A>
    </DL><p>
</DL><p>"#;

        let (nodes, skipped) = import_html(source).unwrap();
        assert_eq!(skipped, 1);
        assert_eq!(nodes[0].name, "研发 & café");
        let nested = &nodes[0].children().unwrap()[0];
        assert_eq!(nested.name, "文档 🚀");
        let bookmark = &nested.children().unwrap()[0];
        assert_eq!(bookmark.name, "Help < guide ©");
        assert_eq!(bookmark.url(), Some("https://example.test/a?q=1&x=2"));
        assert_eq!(import_html(&export_html(&nodes)).unwrap(), (nodes, 0));
    }

    #[test]
    fn search_keeps_ancestors_and_matches_titles_or_urls_case_insensitively() {
        let (entries, _) = import_html(
            r#"<DL><H3>Folder</H3><DL>
            <A HREF="https://example.test/guide">Read me</A>
            <A HREF="https://example.test/other">GUIDE notes</A>
            <A HREF="https://example.test/skip">Skip me</A>
        </DL></DL>"#,
        )
        .unwrap();
        let folder = entries[0].ui("guide").unwrap();
        assert_eq!(folder["name"], "Folder");
        assert_eq!(folder["children"].as_array().unwrap().len(), 2);
        assert_eq!(folder["children"][0]["name"], "Read me");
        assert_eq!(folder["children"][1]["name"], "GUIDE notes");
        assert!(entries[0].ui("nowhere").is_none());
    }

    #[test]
    fn concurrent_adds_keep_separate_ids_and_a_bad_file_is_not_replaced() {
        let directory =
            std::env::temp_dir().join(format!("traychrome-bookmarks-race-{}", std::process::id()));
        let target = directory.join(FILE_NAME);
        std::thread::scope(|scope| {
            for index in 0..6 {
                let directory = &directory;
                scope.spawn(move || handle(directory, "add", &json!({"name": format!("Bookmark {index}"), "url": "https://example.test/"})).unwrap());
            }
        });

        let bookmarks = handle(&directory, "list", &Value::Null).unwrap();
        let rows = bookmarks.as_array().unwrap();
        let ids: HashSet<_> = rows.iter().map(|row| row["id"].as_str().unwrap()).collect();
        assert_eq!(rows.len(), 6);
        assert_eq!(ids.len(), 6);

        let damaged = br#"{"version":1,"roots":{"bookmark_bar":{"id":"1","name":"corrupt","type":"url","url":"https://example.test"}}}"#;
        std::fs::write(&target, damaged).unwrap();
        assert!(handle(&directory, "add", &json!({"name": "Rejected"})).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), damaged);

        std::fs::remove_file(target).unwrap();
        std::fs::remove_file(directory.join("Bookmarks.chrome.json.lock")).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn prevents_cycles_and_preserves_ids_across_edits_and_imports() {
        let directory =
            std::env::temp_dir().join(format!("traychrome-bookmarks-test-{}", std::process::id()));
        let _ = std::fs::create_dir(&directory);
        let target = directory.join(FILE_NAME);
        assert!(!target.exists());

        let folder = handle(&directory, "add", &json!({"name": "父文件夹"})).unwrap();
        let child = handle(
            &directory,
            "add",
            &json!({"name": "Child", "parent": folder["id"]}),
        )
        .unwrap();
        assert!(handle(
            &directory,
            "move",
            &json!({"id": folder["id"], "parent": child["id"]})
        )
        .is_err());
        assert_eq!(
            handle(&directory, "list", &Value::Null).unwrap()[0]["children"][0],
            child
        );

        let imported = handle(
            &directory,
            "import_chrome",
            &json!({"document": {
            "roots": {
                "bookmark_bar": { "id": "1", "name": "书签栏", "type": "folder", "children": [
                    {"id": "2", "name": "New", "type": "url", "url": "https://example.test/"},
                    {"id": "3", "name": "Unsafe", "type": "url", "url": "file:///secret"},
                ]}
            },
            "version": 1,
        }, "parent": child["id"]}),
        )
        .unwrap();
        assert_eq!(imported, json!({"imported": 1, "skipped": 1}));

        let tree = handle(&directory, "list", &Value::Null).unwrap();
        let imported_id = tree[0]["children"][0]["children"][0]["id"].clone();
        assert_ne!(imported_id, folder["id"]);
        assert_ne!(imported_id, child["id"]);
        assert!(handle(
            &directory,
            "move",
            &json!({"id": imported_id, "parent": null})
        )
        .is_ok());
        let edited = handle(
            &directory,
            "edit",
            &json!({"id": imported_id, "name": "Edited", "url": "https://example.test/edit"}),
        )
        .unwrap();
        assert_eq!(edited["id"], imported_id);
        assert_eq!(edited["name"], "Edited");
        assert!(handle(&directory, "delete", &json!({"id": imported_id}))
            .unwrap()
            .as_bool()
            .unwrap());
        let new = handle(&directory, "add", &json!({"name": "After deletion"})).unwrap();
        assert_ne!(new["id"], imported_id);

        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
        assert_eq!(saved["version"], 1);
        assert_eq!(saved["roots"]["bookmark_bar"]["type"], "folder");
        std::fs::remove_file(target).unwrap();
        let _ = std::fs::remove_file(directory.join("Bookmarks.chrome.json.lock"));
        let _ = std::fs::remove_dir(directory);
    }
}
