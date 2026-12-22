//! Links found in a terminal's text and problems read off a program's output by the matchers, without a terminal: the C#
//! `TerminalLinksAndProblemsTests` and `TerminalProblemWrapsTests`.

use horizon_terminal::problems::links;
use horizon_terminal::problems::{Problem, ProblemMatcher, ProblemReader};

fn folder() -> String {
    std::env::temp_dir().join("repo").to_string_lossy().into_owned()
}

fn there(path: &str) -> bool {
    let path = path.replace('\\', "/");
    ["/repo/src/Program.cs", "/repo/game.py", "/repo/src/main.rs", "/repo/shaders/lit.slang"].iter().any(|file| path.ends_with(file))
}

fn find(line: &str) -> Vec<links::TerminalLink> {
    links::find(line, Some(&folder()), Some(&there))
}

fn chars_between(line: &str, from: usize, to: usize) -> String {
    line.chars().skip(from).take(to - from).collect()
}

#[test]
fn a_file_with_a_line_after_it_is_a_link() {
    for (line, number, column) in [
        ("src/Program.cs:42", 42, 0),
        ("  at Run() src/Program.cs:42:7 here", 42, 7),
        ("src/Program.cs(42,7): error CS1002: ; expected", 42, 7),
        ("src/Program.cs(42)", 42, 0),
    ] {
        let found = find(line);
        assert_eq!(found.len(), 1, "{line}");
        let link = &found[0];
        assert_eq!((link.line, link.column), (number, column), "{line}");
        assert!(link.file.as_deref().unwrap().ends_with("Program.cs"));
        assert_eq!(chars_between(line, link.from, link.from + "src/Program.cs".len()), "src/Program.cs");
        assert!(!link.is_url());
    }
}

#[test]
fn the_ways_runtimes_say_a_place_are_links() {
    let python = find("  File \"game.py\", line 3, in <module>");
    assert_eq!(python.len(), 1);
    assert_eq!(python[0].line, 3);

    let path = std::path::Path::new(&folder()).join("src").join("Program.cs");
    let stack = format!("   at Game.Main() in {}:line 12", path.to_string_lossy());
    let found = find(&stack);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 12);
}

#[test]
fn a_url_is_a_link_and_a_file_that_isnt_there_isnt() {
    let found = find("see https://example.com/docs/page?x=1, or missing.cs:3");
    assert_eq!(found.len(), 1);
    assert!(found[0].is_url());
    assert_eq!(found[0].target, "https://example.com/docs/page?x=1");

    let line = "see https://example.com/docs/page?x=1";
    assert_eq!(links::at(line, 8, Some(&folder()), Some(&there)).map(|link| link.target), Some("https://example.com/docs/page?x=1".to_string()));
    assert_eq!(links::at(line, 1, Some(&folder()), Some(&there)), None);
}

#[test]
fn a_path_is_made_whole_from_the_folder_the_shell_is_in() {
    let seen = std::cell::RefCell::new(Vec::new());
    let exists = |path: &str| {
        seen.borrow_mut().push(path.replace('\\', "/"));
        true
    };
    let full = links::resolve("../game.py", Some("/work/repo/src"), Some(&exists)).unwrap();
    assert!(full.replace('\\', "/").ends_with("/work/repo/game.py"), "{full}");
    let full = links::resolve("./a/./b/../c.rs", Some("/work"), Some(&exists)).unwrap();
    assert!(full.replace('\\', "/").ends_with("/work/a/c.rs"), "{full}");
    assert_eq!(links::resolve("/etc/hosts", Some("/work"), Some(&|_: &str| false)), None);
    assert!(links::resolve("C:\\src\\a.cs", Some("/work"), Some(&exists)).unwrap().starts_with("C:"));
}

fn read(output: &str) -> Vec<Problem> {
    let mut reader = ProblemReader::shipped();
    reader.feed_str(output)
}

fn read_wide(output: &str, width: usize) -> Vec<Problem> {
    let mut reader = ProblemReader::shipped();
    reader.set_columns(width);
    reader.feed_str(output)
}

#[test]
fn dotnet_errors_and_warnings_are_read() {
    let problems = read(
        "\u{1b}[31mC:\\repo\\src\\Program.cs(12,5): error CS1002: ; expected [C:\\repo\\App.csproj]\u{1b}[0m\r\n\
         C:\\repo\\src\\Game.cs(3,1): warning CS0168: The variable 'x' is declared but never used [C:\\repo\\App.csproj]\r\n\
         Build FAILED.\r\n",
    );

    assert_eq!(problems.len(), 2);
    assert_eq!((problems[0].file.as_str(), problems[0].line, problems[0].column, problems[0].message.as_str(), problems[0].warning), ("C:\\repo\\src\\Program.cs", 12, 5, "CS1002: ; expected", false));
    assert!(problems[1].warning);
    assert_eq!(problems[1].message, "CS0168: The variable 'x' is declared but never used");
    assert_eq!(problems[0].matcher, "dotnet");
}

#[test]
fn a_python_traceback_is_read_where_it_happened() {
    let problems = read("Traceback (most recent call last):\n  File \"main.py\", line 9, in <module>\n    run()\n  File \"game.py\", line 3, in run\n    1 / 0\nZeroDivisionError: division by zero\n");
    assert_eq!(problems.len(), 1);
    assert_eq!((problems[0].file.as_str(), problems[0].line, problems[0].message.as_str()), ("game.py", 3, "ZeroDivisionError: division by zero"));
}

#[test]
fn a_python_exception_with_no_place_before_it_is_not_one() {
    // an indented source line, then something that looks like an exception type on its own
    assert!(read("    run()\nValueError\n").is_empty());
    // a place from a traceback before is not carried into the next run
    let problems = read("Traceback (most recent call last):\n  File \"a.py\", line 1, in <module>\nKeyError: 'x'\nTraceback (most recent call last):\nKeyError: 'y'\n");
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].message, "KeyError: 'x'");
}

#[test]
fn gcc_rust_and_slang_are_read() {
    let gcc = read("src/main.c:7:12: error: expected ';' before '}' token\n");
    assert_eq!((gcc[0].file.as_str(), gcc[0].line, gcc[0].column), ("src/main.c", 7, 12));

    let rust = read("error[E0308]: mismatched types\n  --> src/main.rs:4:18\n   |\n");
    assert_eq!((rust[0].file.as_str(), rust[0].line, rust[0].column, rust[0].message.as_str()), ("src/main.rs", 4, 18, "E0308: mismatched types"));

    let slang = read("shaders/lit.slang(31): error 30019: expected an expression of type 'float4'\n");
    assert_eq!((slang[0].file.as_str(), slang[0].line), ("shaders/lit.slang", 31));
}

#[test]
fn msvc_clang_and_hidl_are_read() {
    let msvc = read("1>C:\\repo\\a.cpp(12,3): fatal error C1083: Cannot open include file: 'x.h'\n");
    assert_eq!((msvc[0].file.as_str(), msvc[0].line, msvc[0].column, msvc[0].matcher.as_str()), ("C:\\repo\\a.cpp", 12, 3, "msvc"));
    assert_eq!(msvc[0].message, "C1083: Cannot open include file: 'x.h'");

    let hidl = read("scripts/boot.hor:4:9: unexpected token\n");
    assert_eq!((hidl[0].file.as_str(), hidl[0].line, hidl[0].column, hidl[0].message.as_str()), ("scripts/boot.hor", 4, 9, "unexpected token"));
}

#[test]
fn a_rust_warning_is_a_warning_and_a_two_line_problem_keeps_the_last_message() {
    let problems = read("warning: unused variable: `x`\n --> src/main.rs:3:9\nerror: aborting due to previous error\n");
    assert_eq!(problems.len(), 1);
    assert!(problems[0].warning);
    assert_eq!((problems[0].file.as_str(), problems[0].line, problems[0].column), ("src/main.rs", 3, 9));
}

#[test]
fn d_says_where_with_a_caret_under_the_code_or_with_its_column() {
    let problems = read(
        "source\\app.d(11): Error: cannot implicitly convert expression `\"text\"` of type `string` to `int`\n\
             \x20   int wrong = \"text\";\n\
             \x20               ^\n\
         main.d(4,8): Deprecation: `old` is deprecated\n\
         util.d(9): Error: undefined identifier `x`\n\
             \x20   x++;\n\
             \x20   ^\n\
         Error C:\\D\\dmd2\\windows\\bin64\\dmd.exe failed with exit code 1.\n",
    );

    assert_eq!(problems.len(), 3);
    assert_eq!((problems[0].file.as_str(), problems[0].line, problems[0].column, problems[0].warning), ("source\\app.d", 11, 17, false));
    assert_eq!((problems[1].file.as_str(), problems[1].line, problems[1].column, problems[1].warning), ("main.d", 4, 8, true));
    assert_eq!((problems[2].file.as_str(), problems[2].line, problems[2].column), ("util.d", 9, 5));
}

#[test]
fn a_d_problem_without_a_caret_is_still_read_when_the_lines_after_it_go_by() {
    let problems = read("a.d(1): Error: x\nnothing\nnothing again\nnothing more\n");
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].column, 0);
}

#[test]
fn a_d_or_dotnet_program_stopped_by_an_exception_says_where_it_was_thrown() {
    let d = read("core.exception.ArrayIndexError@util.d(15): index [5] is out of bounds for array of length 5\n----------------\n");
    assert_eq!((d[0].file.as_str(), d[0].line, d[0].message.as_str()), ("util.d", 15, "core.exception.ArrayIndexError: index [5] is out of bounds for array of length 5"));

    let dotnet = read(
        "Unhandled exception. System.InvalidOperationException: Sequence contains no elements\n\
            \x20  at System.Linq.ThrowHelper.ThrowNoElementsException()\n\
            \x20  at Program.<Main>$(String[] args) in C:\\repo\\src\\Program.cs:line 7\n",
    );
    assert_eq!((dotnet[0].file.as_str(), dotnet[0].line, dotnet[0].warning), ("C:\\repo\\src\\Program.cs", 7, false));
    assert!(dotnet[0].message.starts_with("System.InvalidOperationException: "));
}

#[test]
fn a_line_that_comes_in_pieces_is_read_once_it_is_whole() {
    let mut reader = ProblemReader::shipped();
    assert!(reader.feed_str("src/main.c:7:1").is_empty());
    let problems = reader.feed_str("2: warning: unused variable\n");
    assert_eq!(problems.len(), 1);
    assert!(problems[0].warning);
}

#[test]
fn a_letter_split_across_two_feeds_is_put_back_together() {
    let bytes = "src/main.c:7:3: error: wrong é here\n".as_bytes();
    let split = bytes.iter().position(|&b| b == 0xC3).unwrap() + 1;
    let mut reader = ProblemReader::shipped();
    assert!(reader.feed(&bytes[..split]).is_empty());
    let problems = reader.feed(&bytes[split..]);
    assert_eq!(problems.len(), 1);
    assert!(problems[0].message.contains("é"));
}

#[test]
fn plain_output_says_nothing() {
    assert!(read("Restore complete (0.4s)\nHello, World!\nPS C:\\repo> dir\n  Directory: C:\\repo\n").is_empty());
}

const A: &str = "\u{1b}]133;A\u{7}";
const B: &str = "\u{1b}]133;B\u{7}";
const C: &str = "\u{1b}]133;C\u{7}";

#[test]
fn an_error_typed_at_a_prompt_with_marks_is_no_error_and_what_the_command_writes_is() {
    // bash's prompt ends in $, which no pattern keeps out, the marks round it do
    let typed = format!("{A}me@box:/repo$ {B}printf '%s\\n' '/repo/src/Program.cs(12,5): error CS1002: ; expected'\n");
    assert!(read(&typed).is_empty());
    assert_eq!(read(&format!("{typed}{C}/repo/src/Program.cs(12,5): error CS1002: ; expected\n")).len(), 1);
}

#[test]
fn a_line_loses_its_prompts_and_what_was_typed_at_them() {
    for (raw, kept) in [
        ("plain output".to_string(), "plain output".to_string()),
        (format!("{A}PS C:\\> {B}dir"), String::new()),
        (format!("{B}the end of a prompt from the line before"), String::new()),
        (format!("an error, then the next prompt drawn on the same line{A}PS C:\\> {B}"), "an error, then the next prompt drawn on the same line".to_string()),
        (format!("{A}$ {B}make{C}output after the mark"), format!("{C}output after the mark")),
        (format!("one{A}$ {B}a{C}two{A}$ {B}b"), format!("one{C}two")),
        (format!("{A}{B}C:\\hex\\Program.cs(12,5): error CS1002: ; expected"), "C:\\hex\\Program.cs(12,5): error CS1002: ; expected".to_string()),
    ] {
        assert_eq!(ProblemReader::without_prompts(&raw), kept, "{raw:?}");
    }
}

#[test]
fn a_matcher_of_your_own_is_read_with_the_shipped_ones() {
    let mut matchers = ProblemMatcher::shipped();
    matchers.push(ProblemMatcher::new("mine", r"^(?<file>\S+\.xyz)@(?<line>\d+): (?<kind>error|warning) - (?<message>.*)$", None).unwrap());
    let mut reader = ProblemReader::new(matchers);
    let problems = reader.feed_str("a.xyz@7: warning - careful\n");
    assert_eq!((problems[0].file.as_str(), problems[0].line, problems[0].warning, problems[0].message.as_str(), problems[0].matcher.as_str()), ("a.xyz", 7, true, "careful", "mine"));
    assert!(ProblemMatcher::new("bad", "(", None).is_err());
}

#[test]
fn a_matcher_tried_on_a_line_by_itself() {
    let gcc = ProblemMatcher::shipped().into_iter().find(|m| m.name == "gcc").unwrap();
    assert!(gcc.match_line("hello").is_none());
    assert_eq!(gcc.match_line("a.c:1: error: x").map(|p| p.line), Some(1));
    assert!(gcc.match_pair("a.c:1: error: x", "b").is_none());
}

// Windows' console draws a line too long for the terminal a row at a time

const PATH: &str = r"C:\Users\bogz\AppData\Local\Temp\scratch\repos\engine\Horizon.UI\Components\Controls\Settings\SettingsPage.Reveal.cs";
const MESSAGE: &str = "'SettingsPage.Place' hides inherited member 'UIComponent.Place(UIRect)'. Use the new keyword if hiding was intended.";

fn last_letter(row: &str) -> char {
    let mut plain = String::new();
    let chars: Vec<char> = row.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '\u{1b}' && chars.get(at + 1) == Some(&'[') {
            at += 2;
            while at < chars.len() && !('@'..='~').contains(&chars[at]) {
                at += 1;
            }
            at += 1;
        } else {
            plain.push(chars[at]);
            at += 1;
        }
    }
    plain.chars().last().unwrap()
}

// A line drawn the way ConPTY draws one longer than the terminal, a row at a time, each after the first started by
// putting the cursor back on the edge of the row before and writing its last letter again. Colours count for nothing
fn as_console_draws(line: &str, width: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut rows = vec![String::new()];
    let mut drawn = 0;
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '\u{1b}' {
            let mut end = at + 2;
            while !('@'..='~').contains(&chars[end]) {
                end += 1;
            }
            rows.last_mut().unwrap().extend(&chars[at..=end]);
            at = end + 1;
            continue;
        }
        if drawn == width {
            rows.push(String::new());
            drawn = 0;
        }
        rows.last_mut().unwrap().push(chars[at]);
        drawn += 1;
        at += 1;
    }

    let mut said = rows[0].clone();
    for row in 1..rows.len() {
        said.push_str(&format!("\r\n\u{1b}[5;{width}H{}{}", last_letter(&rows[row - 1]), rows[row]));
    }
    said.push_str("\r\n");
    said
}

#[test]
fn a_warning_broken_at_the_edge_is_read_whole() {
    for width in [40, 127, 200] {
        let line = format!("    {PATH}(97,56): warning CS0108: {MESSAGE}");
        let problems = read_wide(&as_console_draws(&line, width), width);
        assert_eq!(problems.len(), 1, "{width}");
        assert_eq!(problems[0].file, PATH);
        assert_eq!((problems[0].line, problems[0].column), (97, 56));
        assert_eq!(problems[0].message, format!("CS0108: {MESSAGE}"));
        assert!(problems[0].warning);
    }
}

#[test]
fn a_coloured_error_broken_at_the_edge_is_read_whole() {
    let cut = PATH.len() - 22;
    let line = format!(
        "    {}\u{1b}[1m{}\u{1b}[22m(130,47): \u{1b}[31m\u{1b}[1merror\u{1b}[m \u{1b}[31m\u{1b}[1mCS0029\u{1b}[m: Cannot implicitly convert type 'string' to 'int'\u{1b}[K",
        &PATH[..cut],
        &PATH[cut..]
    );
    let output = as_console_draws(&line, 60) + &as_console_draws(&format!("    {PATH}(1,2): warning CS8602: Dereference of a possibly null reference."), 60);
    let problems = read_wide(&output, 60);

    assert_eq!(problems.len(), 2);
    assert_eq!((problems[0].file.as_str(), problems[0].line, problems[0].message.as_str(), problems[0].warning), (PATH, 130, "CS0029: Cannot implicitly convert type 'string' to 'int'", false));
    assert_eq!(problems[1].message, "CS8602: Dereference of a possibly null reference.");
}

#[test]
fn a_line_broken_before_a_space_is_read_whole() {
    // What a build in a terminal 180 wide came out as, the colon written again on the edge, a new line, the rest
    let first = format!("    {PATH}(130,47):");
    let width = first.chars().count();
    let said = format!("{first}\r\n\u{1b}[12;{width}H:\r\n \u{1b}[31m\u{1b}[1merror\u{1b}[m \u{1b}[31m\u{1b}[1mCS0029\u{1b}[m: Cannot implicitly convert type 'string' to 'int'\u{1b}[K\r\n");

    let problems = read_wide(&said, width);
    assert_eq!(problems.len(), 1);
    assert_eq!((problems[0].file.as_str(), problems[0].line, problems[0].column, problems[0].warning), (PATH, 130, 47, false));
    assert_eq!(problems[0].message, "CS0029: Cannot implicitly convert type 'string' to 'int'");
}

#[test]
fn a_line_broken_in_a_coloured_word_is_read_whole() {
    // The colour said again before the cursor goes back to the edge
    let first = format!("    {PATH}(48,6): \u{1b}[33m\u{1b}[1mwarn");
    let width = format!("    {PATH}(48,6): warn").chars().count();
    let said = format!("{first}\u{1b}[m\r\n\u{1b}[33m\u{1b}[1m\u{1b}[12;{width}Hning\u{1b}[m \u{1b}[33m\u{1b}[1mCA2255\u{1b}[m: The 'ModuleInitializer' attribute is only intended for apps\r\n");

    let problems = read_wide(&said, width);
    assert_eq!(problems.len(), 1);
    assert_eq!((problems[0].file.as_str(), problems[0].line, problems[0].warning), (PATH, 48, true));
    assert_eq!(problems[0].message, "CA2255: The 'ModuleInitializer' attribute is only intended for apps");
}

#[test]
fn a_warning_drawn_over_a_progress_line_is_read() {
    // The progress of the build on a row, the cursor put back at the start of it, and the warning drawn over it
    let said = "  Horizon.UI net11.0 CoreCompile (1,2s)\u{1b}[12;1H".to_string() + r"C:\repo\A.cs(3,1): warning CS0168: never used" + "\u{1b}[K\r\n";
    let problems = read_wide(&said, 120);
    assert_eq!(problems.len(), 1);
    assert_eq!((problems[0].file.as_str(), problems[0].message.as_str()), (r"C:\repo\A.cs", "CS0168: never used"));

    // The same with a carriage return on its own, a line drawn over from its start
    let problems = read_wide(&("Restoring 40%\rRestoring 80%\r".to_string() + r"C:\repo\A.cs(3,1): error CS1002: ; expected" + "\r\n"), 120);
    assert_eq!(problems.len(), 1);
    assert_eq!((problems[0].file.as_str(), problems[0].warning), (r"C:\repo\A.cs", false));

    // Two carriage returns before the new line end it all the same
    assert_eq!(read_wide(&(r"C:\repo\A.cs(3,1): error CS1002: ; expected".to_string() + "\r\r\n"), 120).len(), 1);
}

#[test]
fn a_package_warning_of_a_project_with_a_whole_path_is_read() {
    let project = r"C:\repo\Horizon.HIDL\Horizon.HIDL.csproj";
    let problems = read_wide(&format!("    {project} : warning NU1903: Package 'X' 1.0 has a known high severity vulnerability\r\n"), 0);
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].file, project);
    assert_eq!(problems[0].message, "NU1903: Package 'X' 1.0 has a known high severity vulnerability");
    assert!(problems[0].warning);
}

#[test]
fn a_line_as_wide_as_the_terminal_and_the_next_are_two_lines() {
    let first = format!("{:!<60}", r"C:\repo\Program.cs(1,1): error CS1002: ; expected");
    let problems = read_wide(&format!("{first}\r\nC:\\repo\\Game.cs(3,1): warning CS0168: never used\r\n"), 60);

    assert_eq!(problems.len(), 2);
    assert_eq!(problems[1].file, r"C:\repo\Game.cs");
}

#[test]
fn a_path_broken_onto_the_line_before_is_put_back_together_when_that_is_a_file() {
    let project = r"C:\repo\Horizon.HIDL\Horizon.HIDL.csproj";
    let mut reader = ProblemReader::shipped();
    reader.set_exists(Some(Box::new(move |file: &str| file == project)));
    let mut problems = reader.feed_str("    C:\\repo\\Horizon.HI\r\nDL\\Horizon.HIDL.csproj : warning NU1903: Package 'X' 1.0 has a known high severity vulnerability\r\n");
    problems.extend(reader.feed_str("Building...\r\nnowhere\\Thing.csproj : warning NU1903: Package 'X' 1.0 has a known high severity vulnerability\r\n"));

    let files: Vec<&str> = problems.iter().map(|problem| problem.file.as_str()).collect();
    assert_eq!(files, [project, r"nowhere\Thing.csproj"]);
}

#[test]
fn a_line_held_at_the_edge_is_read_when_the_prompt_comes() {
    let line = format!("{:!<60}", r"C:\repo\Program.cs(1,1): error CS1002: ; expected");
    assert!(read_wide(&format!("{line}\r\n"), 60).is_empty());
    assert_eq!(read_wide(&format!("{line}\r\n\u{1b}]133;A\u{7}PS C:\\repo> "), 60).len(), 1);
}

#[test]
fn a_very_long_line_does_not_grow_without_end() {
    let long = "x".repeat(100_000);
    let mut reader = ProblemReader::shipped();
    assert!(reader.feed_str(&format!("{long}\n")).is_empty());
    assert_eq!(reader.feed_str("a.c:1: error: still works\n").len(), 1);
}
