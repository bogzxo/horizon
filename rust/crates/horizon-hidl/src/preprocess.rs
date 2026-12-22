//! The preprocessor: `#define`, `#undef`, `#if`, `#ifdef`, `#ifndef`, `#elif`, `#else`, `#endif`.
//!
//! A line that starts with `#` (after white space) is a directive; a `#` anywhere else (a colour in a text) is not.
//! Directive lines and lines of a branch that is left out are blanked rather than removed, so line numbers in errors
//! are the ones of the file.

use std::collections::BTreeMap;

use crate::Error;

struct Block {
    keeping: bool,
    taken: bool,
    outer: bool,
    line: u32,
}

fn has_directive(source: &str) -> bool {
    source
        .lines()
        .any(|line| line.trim_start().starts_with('#'))
}

/// Applies the directives of `source`, `defines` is what is defined when it starts and what is defined when it ends.
pub(crate) fn process(
    source: &str,
    defines: &mut BTreeMap<String, String>,
) -> Result<String, Error> {
    if !has_directive(source) {
        return Ok(source.to_string());
    }
    let mut out = String::with_capacity(source.len());
    let mut blocks: Vec<Block> = Vec::new();
    let mut keeping = true;
    let mut lines = source.split('\n').enumerate().peekable();
    while let Some((index, line)) = lines.next() {
        let number = index as u32 + 1;
        let trimmed = line.trim();
        let carriage = line.ends_with('\r');
        if trimmed.starts_with('#') {
            let column = (line.len() - line.trim_start().len()) as u32 + 1;
            directive(
                &trimmed[1..],
                defines,
                &mut blocks,
                &mut keeping,
                number,
                column,
            )?;
            if carriage {
                out.push('\r');
            }
        } else if keeping {
            out.push_str(line);
        } else if carriage {
            out.push('\r');
        }
        if lines.peek().is_some() {
            out.push('\n');
        }
    }
    if let Some(open) = blocks.last() {
        return Err(Error::new(
            format!(
                "The #if on line {} is never closed with an #endif.",
                open.line
            ),
            open.line,
            1,
        ));
    }
    Ok(out)
}

fn directive(
    text: &str,
    defines: &mut BTreeMap<String, String>,
    blocks: &mut Vec<Block>,
    keeping: &mut bool,
    line: u32,
    column: u32,
) -> Result<(), Error> {
    let (name, rest) = match text.find([' ', '\t']) {
        Some(space) => (&text[..space], text[space + 1..].trim()),
        None => (text, ""),
    };
    match name {
        "define" => {
            if *keeping {
                let (defined, value) = name_and_value(rest, line, column, "#define")?;
                defines.insert(defined, value);
            }
        }
        "undef" => {
            if *keeping {
                let (undefined, _) = name_and_value(rest, line, column, "#undef")?;
                defines.remove(&undefined);
            }
        }
        "if" | "ifdef" | "ifndef" => {
            let wanted = condition(rest, defines, line, column, name == "ifndef")?;
            blocks.push(Block {
                keeping: *keeping && wanted,
                taken: wanted,
                outer: *keeping,
                line,
            });
            *keeping = *keeping && wanted;
        }
        "elif" => {
            let block = blocks
                .last_mut()
                .ok_or_else(|| Error::new("An #elif with no #if before it.", line, column))?;
            let wanted = !block.taken && condition(rest, defines, line, column, false)?;
            block.keeping = block.outer && wanted;
            block.taken = block.taken || wanted;
            *keeping = block.keeping;
        }
        "else" => {
            let block = blocks
                .last_mut()
                .ok_or_else(|| Error::new("An #else with no #if before it.", line, column))?;
            block.keeping = block.outer && !block.taken;
            block.taken = true;
            *keeping = block.keeping;
        }
        "endif" => {
            let block = blocks
                .pop()
                .ok_or_else(|| Error::new("An #endif with no #if before it.", line, column))?;
            *keeping = block.outer;
        }
        _ => {
            return Err(Error::new(
                format!(
                    "There is no #{name}, a directive is #define, #undef, #if, #ifdef, #ifndef, #elif, #else or #endif."
                ),
                line,
                column,
            ));
        }
    }
    Ok(())
}

/// A name and whatever comes after it on the line, quotes round that taken off.
fn name_and_value(
    text: &str,
    line: u32,
    column: u32,
    directive: &str,
) -> Result<(String, String), Error> {
    let length = text
        .char_indices()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '_'))
        .map_or(text.len(), |(at, _)| at);
    if length == 0 {
        return Err(Error::new(
            format!("{directive} wants a name after it."),
            line,
            column,
        ));
    }
    let mut value = text[length..].trim();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        value = &value[1..value.len() - 1];
    }
    Ok((text[..length].to_string(), value.to_string()))
}

/// A name, or `!` and a name, defined or not.
fn condition(
    text: &str,
    defines: &BTreeMap<String, String>,
    line: u32,
    column: u32,
    negate: bool,
) -> Result<bool, Error> {
    let (not, text) = match text.strip_prefix('!') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, text),
    };
    let (name, _) = name_and_value(text, line, column, "#if")?;
    Ok(defines.contains_key(&name) != (not != negate))
}

#[cfg(test)]
mod tests {
    use super::process;
    use std::collections::BTreeMap;

    #[test]
    fn only_the_branch_that_is_wanted_is_kept_and_the_lines_stay_where_they_were() {
        let mut defines = BTreeMap::new();
        let kept = process(
            "#define a\n#if a\nlet x = 1;\n#elif b\nlet x = 2;\n#else\nlet x = 3;\n#endif\n#if !a\nlet y = 1;\n#endif\nlet z = 0;",
            &mut defines,
        )
        .unwrap();
        let lines: Vec<&str> = kept.split('\n').collect();
        assert_eq!(lines.len(), 12);
        assert_eq!(lines[2], "let x = 1;");
        assert_eq!(lines[4], "");
        assert_eq!(lines[6], "");
        assert_eq!(lines[9], "");
        assert_eq!(lines[11], "let z = 0;");
    }

    #[test]
    fn crlf_nested_branches_undef_and_inline_hashes_preserve_lines() {
        let mut defines = BTreeMap::new();
        let source = "#define outer\r\n#define inner\r\n#ifdef outer\r\n#ifndef inner\r\nlet a = 1;\r\n#elif inner\r\nlet colour = \"#D97757\";\r\n#endif\r\n#undef inner\r\n#if inner\r\nlet b = 2;\r\n#else\r\nlet c = 3;\r\n#endif\r\n#endif\r\n";
        let kept = process(source, &mut defines).unwrap();
        let lines: Vec<&str> = kept.split('\n').collect();
        assert_eq!(lines.len(), 16);
        assert_eq!(lines[4], "\r");
        assert_eq!(lines[6], "let colour = \"#D97757\";\r");
        assert_eq!(lines[10], "\r");
        assert_eq!(lines[12], "let c = 3;\r");
        assert!(defines.contains_key("outer"));
        assert!(!defines.contains_key("inner"));
    }

    #[test]
    fn invalid_and_unclosed_directives_report_their_line() {
        let mut defines = BTreeMap::new();
        assert_eq!(
            process("let a = 1;\n#nonsense\n", &mut defines)
                .unwrap_err()
                .line,
            2
        );
        assert_eq!(
            process("#if a\nlet a = 1;\n", &mut defines)
                .unwrap_err()
                .line,
            1
        );
        assert_eq!(process("#else\n", &mut defines).unwrap_err().line, 1);
        assert_eq!(process("#elif a\n", &mut defines).unwrap_err().line, 1);
        assert_eq!(process("#endif\n", &mut defines).unwrap_err().line, 1);
    }
}
