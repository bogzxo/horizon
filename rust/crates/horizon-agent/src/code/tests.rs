use std::collections::BTreeSet;
use std::io::{BufReader, PipeReader, PipeWriter};

use horizon_tooling::framing::{ContentLengthReader, ContentLengthWriter};
use horizon_tooling::lsp_features::apply_text_edits;
use horizon_tooling::{ClientOptions, LanguageServer, path_from_uri};
use serde_json::json;

use super::*;
use crate::Folders;

/// A folder with files, a server for `.lang` and `.hor` that calls every line with `wrong` an error, and none for others.
struct Desk {
    folder: tempfile::TempDir,
    served: Option<Arc<LanguageServer>>,
    unsaved: Mutex<HashMap<PathBuf, String>>,
}

impl Desk {
    fn with(files: &[(&str, &str)]) -> Arc<Self> {
        let folder = tempfile::tempdir().expect("a folder");
        for (name, text) in files {
            let path = folder.path().join(name);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            std::fs::write(path, text).expect("written");
        }
        Arc::new(Self { folder, served: None, unsaved: Mutex::default() })
    }

    fn served(files: &[(&str, &str)], answers: fn(&str, &Value) -> Value) -> Arc<Self> {
        let mut desk = Arc::into_inner(Self::with(files)).expect("the only one");
        desk.served = Some(serve(desk.folder.path(), answers));
        Arc::new(desk)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folders().main().join(name)
    }
}

/// A language server on a thread that answers with `answers`.
fn serve(root: &Path, answers: fn(&str, &Value) -> Value) -> Arc<LanguageServer> {
    let (from_client, to_server): (PipeReader, PipeWriter) = std::io::pipe().expect("a pipe");
    let (from_server, to_client) = std::io::pipe().expect("a pipe");
    std::thread::spawn(move || {
        let mut reader = ContentLengthReader::new(BufReader::new(from_client));
        let mut writer = ContentLengthWriter::new(to_client);
        while let Ok(Some(body)) = reader.read_message(false) {
            let asked: Value = serde_json::from_slice(&body).expect("JSON");
            let (Some(id), Some(method)) = (asked.get("id"), asked["method"].as_str()) else {
                continue;
            };
            let result = match method {
                "initialize" => json!({"capabilities": {"hoverProvider": true, "definitionProvider": true, "referencesProvider": true,
                    "renameProvider": true, "codeActionProvider": true, "documentSymbolProvider": true}}),
                _ => answers(method, &asked["params"]),
            };
            if writer.write_message(&json!({"jsonrpc": "2.0", "id": id, "result": result})).is_err() {
                return;
            }
        }
    });
    let options = ClientOptions::new("lang-server", "lang", root.to_string_lossy());
    Arc::new(LanguageServer::over(options, from_server, to_server, None))
}

impl Project for Desk {
    fn folders(&self) -> Folders {
        Folders::new([self.folder.path().to_path_buf()])
    }

    fn text(&self, path: &Path) -> Result<String, String> {
        if let Some(text) = self.unsaved.lock().expect("not poisoned").get(path) {
            return Ok(text.clone());
        }
        std::fs::read_to_string(path).map_err(|why| why.to_string())
    }

    fn unsaved(&self) -> Vec<PathBuf> {
        self.unsaved.lock().expect("not poisoned").keys().cloned().collect()
    }

    fn server(&self, path: &Path) -> Result<Served, NoServer> {
        match &self.served {
            Some(server) if path.extension().is_some_and(|it| it == "lang" || it == "hor") => {
                let known = path.to_string_lossy().into_owned();
                server.open(&known, &self.text(path).map_err(NoServer::Off)?);
                Ok(Served { server: server.clone(), path: known })
            }
            _ => Err(NoServer::Missing { name: "a server".to_owned(), install: Some("get it".to_owned()) }),
        }
    }

    fn servers(&self) -> Vec<Arc<LanguageServer>> {
        self.served.iter().cloned().collect()
    }

    fn busy(&self, _: &Path) -> Option<String> {
        None
    }

    fn problems(&self, path: Option<&Path>) -> Vec<Problem> {
        let files = path.map_or_else(|| crate::files::below(self.folders().main()), |path| vec![path.to_path_buf()]);
        let mut found = Vec::new();
        for path in files {
            for (at, line) in self.text(&path).unwrap_or_default().lines().enumerate() {
                if let Some(column) = line.find("wrong") {
                    let (line, column) = (at as u32 + 1, column as u32 + 1);
                    let message = "this is wrong".to_owned();
                    found.push(Problem { path: path.clone(), line, column, level: Level::Error, message, source: "test".to_owned() });
                }
            }
        }
        found
    }

    fn is_checked(&self, _: &Path) -> bool {
        true
    }

    fn change(&self, change: Change) -> Result<Changed, String> {
        let mut files = BTreeSet::new();
        match change {
            Change::Texts(texts) => {
                for NewText { path, before, text } in texts {
                    assert_eq!(self.text(&path).ok(), before);
                    std::fs::create_dir_all(path.parent().expect("a folder")).map_err(|why| why.to_string())?;
                    std::fs::write(&path, text).map_err(|why| why.to_string())?;
                    files.insert(path);
                }
            }
            Change::Server { edit, .. } => {
                for (uri, edits) in &edit.edits {
                    let path = PathBuf::from(path_from_uri(uri).unwrap_or_else(|| uri.clone()));
                    let text = apply_text_edits(&self.text(&path)?, edits).ok_or("the edits don't fit")?;
                    std::fs::write(&path, text).map_err(|why| why.to_string())?;
                    files.insert(path);
                }
            }
            Change::Move { from, to } => {
                std::fs::rename(&from, &to).map_err(|why| why.to_string())?;
                files.insert(to);
            }
            Change::Delete { path, before } => {
                assert_eq!(self.text(&path), Ok(before));
                std::fs::remove_file(&path).map_err(|why| why.to_string())?;
            }
        }
        Ok(Changed { files: files.into_iter().collect(), ..Changed::default() })
    }

    fn run_command(&self, served: &Served, command: &Value, cancel: &Cancel) -> Result<Changed, String> {
        answer_of(served.server.execute_command(command), cancel).map(|_| Changed::default())
    }
}

fn ask(desk: &Arc<Desk>, tool: &str, arguments: Value) -> Answer {
    Code::new(desk.clone(), Arc::default()).call(tool, arguments, &Cancel::default()).expect("a tool for code")
}

fn said(desk: &Arc<Desk>, tool: &str, arguments: Value) -> String {
    let answer = ask(desk, tool, arguments);
    assert!(!answer.failed, "{}", answer.said());
    answer.said()
}

fn refused(desk: &Arc<Desk>, tool: &str, arguments: Value) -> String {
    let answer = ask(desk, tool, arguments);
    assert!(answer.failed, "{}", answer.said());
    answer.said()
}

#[test]
fn an_edit_answers_with_what_it_broke_and_what_it_mended() {
    let desk = Desk::served(&[("a.lang", "one\nwrong\n")], |_, _| Value::Null);
    let answer = said(&desk, "edit_file", json!({"path": "a.lang", "edits": [{"old": "one", "new": "wrong a\nwrong b"}]}));
    assert_eq!(
        answer,
        "Changed a.lang in line 1.\n2 new problems:\na.lang:2:1 error: this is wrong [test]\na.lang:3:1 error: this is wrong [test]\n3 errors left in what was changed."
    );
    let answer = said(&desk, "edit_file", json!({"path": "a.lang", "content": "fine\n"}));
    assert_eq!(answer, "Replaced all of a.lang, which had 3 lines.\nNo new problems.\n3 problems are gone.");
    let answer = said(&desk, "edit_file", json!({"path": "new/b.lang", "content": "fine\n"}));
    assert!(answer.starts_with("Created new/b.lang."), "{answer}");
}

/// Why a file isn't checked is the same for all of its kind, so it is said once in a chat.
#[test]
fn why_nothing_was_checked_is_said_once() {
    // One for the whole chat.
    let code = Code::new(Desk::with(&[]), Arc::default());
    let answers = ["a.rs", "b.rs", "c.rs"].map(|path| code.call("edit_file", json!({"path": path, "content": "fine\n"}), &Cancel::default()).expect("a tool for code").said());
    let mut answers = answers.into_iter();
    let first = answers.next().expect("an answer");
    assert!(first.contains("Not checked. a server isn't installed") && first.contains("build finds its errors all the same"), "{first}");
    for answer in answers {
        assert!(answer.ends_with("Not checked."), "{answer}");
    }
}

/// Nobody has to open a file first, and an answer without problems says what it doesn't know.
#[test]
fn the_problems_of_a_project_are_those_of_files_that_nobody_opened() {
    let mut files = vec![("scripts/a.hor".to_owned(), "wrong\n"), ("tools/b.py".to_owned(), "x = 1\n"), ("notes.txt".to_owned(), "")];
    let of = |files: &[(String, &str)]| Desk::served(&files.iter().map(|(name, text)| (name.as_str(), *text)).collect::<Vec<_>>(), |_, _| Value::Null);
    let missing = "a server isn't installed, so there is no code sense for this file. The person can install it in Hex, or with \"get it\".";
    assert_eq!(said(&of(&files), "problems", json!({})), format!("1 error, 0 warnings\nscripts/a.hor:1:1 error: this is wrong [test]\n{missing}"));
    assert_eq!(said(&of(&files), "problems", json!({"path": "tools"})), format!("No problems are known.\n{missing}"));
    assert_eq!(said(&of(&files[2..]), "problems", json!({})), "No problems are known.\nThere is no language server for the files here. build may check them.");
    files.extend((0..40).map(|at| (format!("scripts/more{at}.hor"), "")));
    let answer = said(&of(&files), "problems", json!({}));
    assert!(answer.contains("Of 41 files with .hor 27 were looked at. build checks all of the project."), "{answer}");
}

#[test]
fn a_file_goes_away_only_when_that_is_all_that_was_asked() {
    let desk = Desk::with(&[("a.txt", "one\n")]);
    assert!(refused(&desk, "edit_file", json!({"path": "a.txt", "content": "x", "delete": true})).contains("delete alone"));
    assert!(refused(&desk, "edit_file", json!({"path": "b.txt", "delete": true})).contains("isn't there"));
    assert!(refused(&desk, "edit_file", json!({"path": ".", "delete": true})).contains("folder"));
    assert!(said(&desk, "edit_file", json!({"path": "a.txt", "delete": true})).starts_with("Deleted a.txt."));
    assert!(refused(&desk, "read_file", json!({"path": "a.txt"})).len() > 5);
}

#[test]
fn an_edit_never_leaves_the_project() {
    let desk = Desk::with(&[("a.txt", "one\n")]);
    // Elsewhere than on Windows a drive is a name like every other, and the file lies in the project.
    let drive = cfg!(windows).then_some("C:/Windows/b.txt");
    for path in ["../b.txt", ".git/config", ".hex/agents.json", "/etc/b"].into_iter().chain(drive) {
        assert!(refused(&desk, "edit_file", json!({"path": path, "content": "x"})).len() > 10, "{path}");
    }
    assert!(refused(&desk, "edit_file", json!({"path": "a.txt", "text": "x"})).contains("unknown field `text`"));
}

#[test]
fn a_name_is_asked_about_where_it_stands() {
    let desk = Desk::served(&[("a.lang", "x\n  é open(b)\n"), ("b.lang", "def open(gate)\n  gate\nend\n")], |method, params| {
        let folder = params["textDocument"]["uri"].as_str().unwrap_or("").replace("a.lang", "b.lang");
        let place = |line: u32| json!({"uri": folder, "range": {"start": {"line": line, "character": 4}, "end": {"line": line, "character": 8}}});
        match method {
            // Columns count in UTF-16, so the é before the name is one.
            "textDocument/hover" if params["position"] == json!({"line": 1, "character": 4}) => json!({"contents": "opens the gate"}),
            "textDocument/definition" => place(0),
            "textDocument/references" => json!([place(0), place(1)]),
            _ => Value::Null,
        }
    });
    let answer = said(&desk, "symbol", json!({"path": "a.lang", "line": 3, "name": "Gate::open", "want": ["type", "definition", "references", "callers"]}));
    assert_eq!(
        answer,
        "opens the gate\nDefinition: b.lang:1\n    1  def open(gate)\n    2    gate\nReferences: 2 in 1 file\nb.lang\n    1  def open(gate)\n    2  gate\nCalls: lang-server doesn't tell."
    );
    let why = refused(&desk, "symbol", json!({"path": "b.lang", "line": 1, "name": "shut"}));
    assert_eq!(why, "shut isn't in this file. Line 1 is: def open(gate)");
}

#[test]
fn a_language_without_a_server_is_known_by_its_text() {
    let desk = Desk::with(&[("a.py", "def open_gate(coins):\n    return coins\n"), ("b.py", "open_gate(3)\nreopen_gate()\n")]);
    let answer = said(&desk, "symbol", json!({"path": "b.py", "line": 1, "name": "open_gate"}));
    assert_eq!(
        answer,
        "a server isn't installed, so there is no code sense for this file. The person can install it in Hex, or with \"get it\". So this is only what the text says.\n\
         Declared: a.py:1 def open_gate(coins)\nThe word stands in 2 lines\na.py\n    1  def open_gate(coins):\nb.py\n    1  open_gate(3)"
    );
}

#[test]
fn names_are_found_by_a_part_of_them_the_best_first() {
    let desk = Desk::with(&[("a.rs", "fn reopen() {}\nstruct Open;\nfn open_gate() {}\nfn open() {}\n"), ("b.py", "class GateOpener:\n")]);
    let answer = said(&desk, "find_symbols", json!({"query": "open"}));
    let names: Vec<&str> = answer.lines().map(|line| line.rsplit("  ").next().unwrap_or("")).collect();
    assert_eq!(names, ["fn open() {}", "struct Open;", "fn open_gate() {}", "fn reopen() {}", "class GateOpener"], "{answer}");
    let types = said(&desk, "find_symbols", json!({"query": "gate open", "kind": "type"}));
    assert_eq!(types, "b.py:1  class GateOpener");
}

#[test]
fn a_search_reads_what_is_not_saved() {
    let desk = Desk::with(&[("a.rs", "let coins = 1;\n"), ("b.md", "coins\n")]);
    desk.unsaved.lock().expect("not poisoned").insert(desk.path("a.rs"), "x\nlet coins = 2;\n".to_owned());
    assert_eq!(said(&desk, "search", json!({"pattern": r"coins\b", "files": "*.rs"})), "a.rs\n    2  let coins = 2;");
    assert!(said(&desk, "search", json!({"pattern": "Coins"})).contains("Upper and lower case count"));
    assert!(refused(&desk, "search", json!({"pattern": "open("})).contains("backslash"));
    let some = said(&desk, "search", json!({"pattern": "coins", "limit": 1}));
    assert!(some.ends_with("... 1 more. Narrow the pattern or files, or ask with a larger limit."), "{some}");
}

#[test]
fn a_symbol_is_renamed_by_the_server_and_a_file_by_its_place() {
    let desk = Desk::served(&[("a.lang", "open\nopen\n")], |method, params| {
        assert_eq!(method, "textDocument/rename");
        let edit = |line: u32| json!({"range": {"start": {"line": line, "character": 0}, "end": {"line": line, "character": 4}}, "newText": params["newName"]});
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        json!({"changes": {uri: [edit(0), edit(1)]}})
    });
    let answer = said(&desk, "rename", json!({"path": "a.lang", "line": 1, "name": "open", "new_name": "wrong"}));
    assert!(answer.starts_with("open is wrong now, in 1 file:\na.lang\n2 new problems:"), "{answer}");
    assert_eq!(desk.text(&desk.path("a.lang")).expect("there"), "wrong\nwrong\n");
    let answer = said(&desk, "rename", json!({"path": "a.lang", "new_name": "b.lang"}));
    assert!(answer.starts_with("a.lang is b.lang now, in 1 file:\nb.lang"), "{answer}");
    assert!(refused(&desk, "rename", json!({"path": "b.lang", "line": 1, "new_name": "c"})).contains("Give line and name"));
    assert!(refused(&desk, "rename", json!({"path": "b.lang", "new_name": "../c.lang"})).contains(".."));
}

#[test]
fn a_repair_is_chosen_by_its_number_and_only_while_the_text_is_the_same() {
    let desk = Desk::served(&[("a.lang", "wrong\n")], |method, params| {
        assert_eq!(method, "textDocument/codeAction");
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let edit = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 5}}, "newText": "right"});
        json!([{"title": "Move it", "kind": "refactor", "command": {"title": "Move it", "command": "move"}}, {"title": "Make it right", "kind": "quickfix", "edit": {"changes": {uri: [edit]}}}])
    });
    let code = Code::new(desk.clone(), Arc::default());
    let ask = |arguments: Value| code.call("quick_fix", arguments, &Cancel::default()).expect("a tool");
    let too_early = ask(json!({"path": "a.lang", "line": 1, "apply": 1}));
    assert!(too_early.failed && too_early.said().contains("1. Make it right (quickfix)\n2. Move it (refactor)"), "{}", too_early.said());
    let applied = ask(json!({"path": "a.lang", "line": 1, "apply": 1}));
    assert_eq!(applied.said(), "Applied \"Make it right\" in a.lang.\nNo new problems.\n1 problem is gone.");
    let again = ask(json!({"path": "a.lang", "line": 1, "apply": 1}));
    assert!(again.failed && again.said().starts_with("The file changed"), "{}", again.said());
}

#[test]
fn a_folder_is_a_map_and_a_file_its_signatures() {
    let desk = Desk::with(&[("src/a.rs", "/// Opens.\npub fn open() {\n}\nimpl Gate {\n    fn shut(&self) {}\n}\n"), ("src/b.rs", "fn b() { open(); }\n")]);
    assert_eq!(said(&desk, "outline", json!({"path": "src/a.rs"})), "src/a.rs has 6 lines\n    2  pub fn open()\n    5      fn shut(&self) {}");
    let map = said(&desk, "outline", json!({}));
    assert!(map.starts_with("src/a.rs\n    2  pub fn open()"), "{map}");
    assert_eq!(said(&desk, "read_file", json!({"path": "src"})), "src is a folder with\na.rs\nb.rs");
    assert_eq!(said(&desk, "read_file", json!({"path": "src/b.rs:1"})), "    1  fn b() { open(); }");
}

#[test]
fn several_files_are_read_at_once() {
    let long = "a line of words\n".repeat(1_500);
    let files = [("a.txt", "one\ntwo\n"), ("src/b.rs", "fn b() {}\n"), ("src/c.rs", "fn c() {}\n"), ("src/[id].ts", "let id;\n"), ("long/1.md", &long), ("long/2.md", &long), ("long/3.md", "end\n")];
    let desk = Desk::with(&files);
    let rust = "== src/b.rs, 1 line\n    1  fn b() {}\n\n== src/c.rs, 1 line\n    1  fn c() {}";
    assert_eq!(said(&desk, "read_file", json!({"path": "*.rs"})), rust);
    assert_eq!(said(&desk, "read_file", json!({"path": "src/[id].ts"})), "    1  let id;", "a name with a bracket in it is a name");
    let mixed = said(&desk, "read_file", json!({"paths": ["a.txt", "src/b.rs", "src/*.rs", "gone.txt", "*.png"], "lines": 1}));
    assert!(mixed.starts_with("== a.txt, 2 lines\n    1  one\n... 1 more lines, go on with from 2.\n\n== src/b.rs"), "{mixed}");
    assert!(mixed.matches("src/b.rs").count() == 1 && mixed.contains("\ngone.txt isn't there.") && mixed.ends_with("No file is named *.png."), "{mixed}");
    let long = said(&desk, "read_file", json!({"path": "long/*"}));
    assert!(long.starts_with("== long/1.md, 1500 lines\n") && long.contains("\n== long/3.md, 1 line\n"), "a short one still fits");
    assert!(long.ends_with("No room for long/2.md (1500 lines). Ask for them in another call."), "{}", &long[long.len() - 200..]);
    assert!(refused(&desk, "read_file", json!({"path": "*.png"})).contains("No file is named *.png."));
    assert!(refused(&desk, "read_file", json!({})).starts_with("Which file?"));
    assert_eq!(said(&desk, "read_file", json!({"paths": "a.txt"})), "    1  one\n    2  two");
    assert!(refused(&desk, "read_file", json!({"paths": 3})).contains("a text or a list of texts"));
}

#[test]
fn a_declaration_is_shown_to_its_end() {
    let text = "fn a() {\n    1\n}\nfn b() {}\nfn c(\n    x: i32,\n) {\n}\n";
    assert_eq!(beginning_of(text, 0).lines().count(), 3);
    assert_eq!(beginning_of(text, 3), "    4  fn b() {}");
    assert_eq!(beginning_of(text, 4).lines().count(), 3);
}

#[test]
fn every_tool_for_code_is_offered_as_it_reads_its_arguments() {
    let desk = Desk::with(&[]);
    for name in ["problems", "symbol", "find_symbols", "outline", "read_file", "search", "edit_file", "rename", "quick_fix"] {
        let tool = crate::catalog::find(name).expect("offered");
        let fields = tool.input["properties"].as_object().expect("properties");
        // A field that isn't known is named together with all that are.
        let why = refused(&desk, name, json!({"nobody": 1}));
        // A program with databases answers a call with `sql` itself.
        for field in fields.keys().filter(|field| (name, field.as_str()) != ("read_file", "sql")) {
            assert!(why.contains(&format!("`{field}`")), "{name} doesn't take {field}: {why}");
        }
    }
}
