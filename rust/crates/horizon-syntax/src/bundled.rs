// Generated from the grammars/vscode folder: which grammar files are packaged and what their package.json says.
// Each entry is the extension folder of VS Code (as TextMateSharp.Grammars 2.0.4 ships it) with its notice.

/// A grammar file of a package: the path its package.json gives it and its JSON.
pub(crate) struct BundledFile {
    pub path: &'static str,
    pub json: &'static str,
}

/// An extension folder: its `package.json` and the grammar files it contributes.
pub(crate) struct BundledPackage {
    pub package_json: &'static str,
    pub files: &'static [BundledFile],
}

#[cfg(feature = "bundled-grammars")]
pub(crate) static PACKAGES: &[BundledPackage] = &[
    BundledPackage {
        package_json: include_str!("../grammars/vscode/asciidoc/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/asciidoc.tmLanguage.json",
            json: include_str!("../grammars/vscode/asciidoc/syntaxes/asciidoc.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/bat/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/batchfile.tmLanguage.json",
            json: include_str!("../grammars/vscode/bat/syntaxes/batchfile.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/clojure/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/clojure.tmLanguage.json",
            json: include_str!("../grammars/vscode/clojure/syntaxes/clojure.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/coffeescript/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/coffeescript.tmLanguage.json",
            json: include_str!(
                "../grammars/vscode/coffeescript/syntaxes/coffeescript.tmLanguage.json"
            ),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/cpp/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/c.tmLanguage.json",
                json: include_str!("../grammars/vscode/cpp/syntaxes/c.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/cpp.tmLanguage.json",
                json: include_str!("../grammars/vscode/cpp/syntaxes/cpp.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/cpp.embedded.macro.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/cpp/syntaxes/cpp.embedded.macro.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/platform.tmLanguage.json",
                json: include_str!("../grammars/vscode/cpp/syntaxes/platform.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/cuda-cpp.tmLanguage.json",
                json: include_str!("../grammars/vscode/cpp/syntaxes/cuda-cpp.tmLanguage.json"),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/csharp/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/csharp.tmLanguage.json",
            json: include_str!("../grammars/vscode/csharp/syntaxes/csharp.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/css/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/css.tmLanguage.json",
            json: include_str!("../grammars/vscode/css/syntaxes/css.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/dart/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/dart.tmLanguage.json",
            json: include_str!("../grammars/vscode/dart/syntaxes/dart.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/diff/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/diff.tmLanguage.json",
            json: include_str!("../grammars/vscode/diff/syntaxes/diff.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/docker/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/docker.tmLanguage.json",
            json: include_str!("../grammars/vscode/docker/syntaxes/docker.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/fsharp/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/fsharp.tmLanguage.json",
            json: include_str!("../grammars/vscode/fsharp/syntaxes/fsharp.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/git/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/diff.tmLanguage.json",
                json: include_str!("../grammars/vscode/git/syntaxes/diff.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/ignore.tmLanguage.json",
                json: include_str!("../grammars/vscode/git/syntaxes/ignore.tmLanguage.json"),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/go/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/go.tmLanguage.json",
            json: include_str!("../grammars/vscode/go/syntaxes/go.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/groovy/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/groovy.tmLanguage.json",
            json: include_str!("../grammars/vscode/groovy/syntaxes/groovy.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/handlebars/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/Handlebars.tmLanguage.json",
            json: include_str!("../grammars/vscode/handlebars/syntaxes/Handlebars.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/hlsl/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/hlsl.tmLanguage.json",
            json: include_str!("../grammars/vscode/hlsl/syntaxes/hlsl.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/html/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/html.tmLanguage.json",
                json: include_str!("../grammars/vscode/html/syntaxes/html.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/html-derivative.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/html/syntaxes/html-derivative.tmLanguage.json"
                ),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/ini/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/ini.tmLanguage.json",
                json: include_str!("../grammars/vscode/ini/syntaxes/ini.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/ini.tmLanguage.json",
                json: include_str!("../grammars/vscode/ini/syntaxes/ini.tmLanguage.json"),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/java/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/java.tmLanguage.json",
            json: include_str!("../grammars/vscode/java/syntaxes/java.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/javascript/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/JavaScriptReact.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/javascript/syntaxes/JavaScriptReact.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/JavaScript.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/javascript/syntaxes/JavaScript.tmLanguage.json"
                ),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/json/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/JSON.tmLanguage.json",
                json: include_str!("../grammars/vscode/json/syntaxes/JSON.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/JSONC.tmLanguage.json",
                json: include_str!("../grammars/vscode/json/syntaxes/JSONC.tmLanguage.json"),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/julia/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/julia.tmLanguage.json",
            json: include_str!("../grammars/vscode/julia/syntaxes/julia.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/latex/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/TeX.tmLanguage.json",
                json: include_str!("../grammars/vscode/latex/syntaxes/TeX.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/LaTeX.tmLanguage.json",
                json: include_str!("../grammars/vscode/latex/syntaxes/LaTeX.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/Bibtex.tmLanguage.json",
                json: include_str!("../grammars/vscode/latex/syntaxes/Bibtex.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/markdown-latex-combined.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/latex/syntaxes/markdown-latex-combined.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/cpp-grammar-bailout.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/latex/syntaxes/cpp-grammar-bailout.tmLanguage.json"
                ),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/less/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/less.tmLanguage.json",
            json: include_str!("../grammars/vscode/less/syntaxes/less.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/log/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/log.tmLanguage.json",
            json: include_str!("../grammars/vscode/log/syntaxes/log.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/lua/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/lua.tmLanguage.json",
            json: include_str!("../grammars/vscode/lua/syntaxes/lua.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/make/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/make.tmLanguage.json",
            json: include_str!("../grammars/vscode/make/syntaxes/make.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/markdownbasics/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/markdown.tmLanguage.json",
            json: include_str!(
                "../grammars/vscode/markdownbasics/syntaxes/markdown.tmLanguage.json"
            ),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/markdownmath/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/md-math.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/markdownmath/syntaxes/md-math.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/md-math-block.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/markdownmath/syntaxes/md-math-block.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/md-math-inline.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/markdownmath/syntaxes/md-math-inline.tmLanguage.json"
                ),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/objectivec/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/objective-c.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/objectivec/syntaxes/objective-c.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/objective-c++.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/objectivec/syntaxes/objective-c++.tmLanguage.json"
                ),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/pascal/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/pascal.tmLanguage.json",
            json: include_str!("../grammars/vscode/pascal/syntaxes/pascal.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/perl/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/perl.tmLanguage.json",
                json: include_str!("../grammars/vscode/perl/syntaxes/perl.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/perl6.tmLanguage.json",
                json: include_str!("../grammars/vscode/perl/syntaxes/perl6.tmLanguage.json"),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/php/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/php.tmLanguage.json",
                json: include_str!("../grammars/vscode/php/syntaxes/php.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/html.tmLanguage.json",
                json: include_str!("../grammars/vscode/php/syntaxes/html.tmLanguage.json"),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/powershell/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/powershell.tmLanguage.json",
            json: include_str!("../grammars/vscode/powershell/syntaxes/powershell.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/pug/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/pug.tmLanguage.json",
            json: include_str!("../grammars/vscode/pug/syntaxes/pug.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/python/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/MagicPython.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/python/syntaxes/MagicPython.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/MagicRegExp.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/python/syntaxes/MagicRegExp.tmLanguage.json"
                ),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/r/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/r.tmLanguage.json",
            json: include_str!("../grammars/vscode/r/syntaxes/r.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/razor/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/cshtml.tmLanguage.json",
            json: include_str!("../grammars/vscode/razor/syntaxes/cshtml.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/ruby/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/ruby.tmLanguage.json",
            json: include_str!("../grammars/vscode/ruby/syntaxes/ruby.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/rust/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/rust.tmLanguage.json",
            json: include_str!("../grammars/vscode/rust/syntaxes/rust.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/scss/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/scss.tmLanguage.json",
                json: include_str!("../grammars/vscode/scss/syntaxes/scss.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/sassdoc.tmLanguage.json",
                json: include_str!("../grammars/vscode/scss/syntaxes/sassdoc.tmLanguage.json"),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/shaderlab/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/shaderlab.tmLanguage.json",
            json: include_str!("../grammars/vscode/shaderlab/syntaxes/shaderlab.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/shellscript/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/shell-unix-bash.tmLanguage.json",
            json: include_str!(
                "../grammars/vscode/shellscript/syntaxes/shell-unix-bash.tmLanguage.json"
            ),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/sql/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/sql.tmLanguage.json",
            json: include_str!("../grammars/vscode/sql/syntaxes/sql.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/swift/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/swift.tmLanguage.json",
            json: include_str!("../grammars/vscode/swift/syntaxes/swift.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/typescriptbasics/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/TypeScript.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/typescriptbasics/syntaxes/TypeScript.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/TypeScriptReact.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/typescriptbasics/syntaxes/TypeScriptReact.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/jsdoc.ts.injection.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/typescriptbasics/syntaxes/jsdoc.ts.injection.tmLanguage.json"
                ),
            },
            BundledFile {
                path: "./syntaxes/jsdoc.js.injection.tmLanguage.json",
                json: include_str!(
                    "../grammars/vscode/typescriptbasics/syntaxes/jsdoc.js.injection.tmLanguage.json"
                ),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/typst/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/typst.tmLanguage.json",
                json: include_str!("../grammars/vscode/typst/syntaxes/typst.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/typst-code.tmLanguage.json",
                json: include_str!("../grammars/vscode/typst/syntaxes/typst-code.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/typst-markdown-injection.json",
                json: include_str!(
                    "../grammars/vscode/typst/syntaxes/typst-markdown-injection.json"
                ),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/vb/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/asp-vb-net.tmlanguage.json",
            json: include_str!("../grammars/vscode/vb/syntaxes/asp-vb-net.tmlanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/x86asm/package.json"),
        files: &[BundledFile {
            path: "./syntaxes/x86asm.tmLanguage.json",
            json: include_str!("../grammars/vscode/x86asm/syntaxes/x86asm.tmLanguage.json"),
        }],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/xml/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/xml.tmLanguage.json",
                json: include_str!("../grammars/vscode/xml/syntaxes/xml.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/xsl.tmLanguage.json",
                json: include_str!("../grammars/vscode/xml/syntaxes/xsl.tmLanguage.json"),
            },
        ],
    },
    BundledPackage {
        package_json: include_str!("../grammars/vscode/yaml/package.json"),
        files: &[
            BundledFile {
                path: "./syntaxes/yaml.tmLanguage.json",
                json: include_str!("../grammars/vscode/yaml/syntaxes/yaml.tmLanguage.json"),
            },
            BundledFile {
                path: "./syntaxes/yaml.tmLanguage.json",
                json: include_str!("../grammars/vscode/yaml/syntaxes/yaml.tmLanguage.json"),
            },
        ],
    },
];

/// Without the `bundled-grammars` feature no VS Code grammar is packaged; only Horizon's own D, TOML and HIDL ones remain.
#[cfg(not(feature = "bundled-grammars"))]
pub(crate) static PACKAGES: &[BundledPackage] = &[];
