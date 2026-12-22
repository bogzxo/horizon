# Third-party grammar notices

The TextMate grammars in `grammars/vscode` are the grammars VS Code ships as built-in extensions, as packaged by
`TextMateSharp.Grammars` 2.0.4 (MIT, https://github.com/danipen/TextMateSharp) which the C# engine loads at run time.
Each folder keeps the extension's `package.json` and `cgmanifest.json` as shipped and the grammar files its `package.json`
names, byte for byte. Nothing was edited. VS Code's built-in extensions are Copyright (c) Microsoft Corporation, MIT licensed
(https://github.com/microsoft/vscode/blob/main/LICENSE.txt). Every grammar below comes from the upstream project named
beside it, at the commit its `cgmanifest.json` records, under the licence it records. For an MIT licensed component the
copyright line and permission notice are the ones in the upstream repository at that commit, this file does not repeat
them because the manifest does not carry them. Where the manifest carries the licence text it is quoted in full.

The engine's own grammars (D, TOML, HIDL) are not in this folder, they are read from the C# project and the HIDL project.

| Package folder | Component | Upstream | Commit | Version | Licence |
| --- | --- | --- | --- | --- | --- |
| asciidoc | mattneub/AsciiDoc-TextMate-2.tmbundle | https://github.com/mattneub/AsciiDoc-TextMate-2.tmbundle | df611ad3df9b71ebcc55351ee4e88e2dc0537957 | 0.0.0 | MIT |
| bat | mmims/language-batchfile | https://github.com/mmims/language-batchfile | 6154ae25a24e01ac9329e7bcf958e093cd8733a9 | 0.7.6 | MIT |
| clojure | atom/language-clojure | https://github.com/atom/language-clojure | 45bdb881501d0b8f8b707ca1d3fcc8b4b99fca03 | 0.22.8 | MIT |
| coffeescript | atom/language-coffee-script | https://github.com/atom/language-coffee-script | 0f6db9143663e18b1ad00667820f46747dba495e | 0.49.3 | MIT |
| cpp | jeff-hykin/better-cpp-syntax | https://github.com/jeff-hykin/better-cpp-syntax | 924295fc44bde1a00fab60da3a2caca4509adb25 | 1.15.18 | MIT |
| cpp | jeff-hykin/better-c-syntax | https://github.com/jeff-hykin/better-c-syntax | 34712a6106a4ffb0a04d2fa836fd28ff6c5849a4 | 1.13.2 | MIT |
| cpp | textmate/c.tmbundle | https://github.com/textmate/c.tmbundle | 60daf83b9d45329524f7847a75e9298b3aae5805 | 0.0.0 | TextMate Bundle License |
| cpp | NVIDIA/cuda-cpp-grammar | https://github.com/NVIDIA/cuda-cpp-grammar | 81e88eaec5170aa8585736c63627c73e3589998c | 0.0.0 | MIT |
| csharp | dotnet/csharp-tmLanguage | https://github.com/dotnet/csharp-tmLanguage | 16612717ccd557383c0c821d7b6ae6662492ffde | 0.1.0 | MIT |
| css | atom/language-css | https://github.com/atom/language-css | 4a6dc90f332bfa72c88192513435a64013d9aad4 | 0.45.1 | GitHub License |
| dart | dart-lang/dart-syntax-highlight | https://github.com/dart-lang/dart-syntax-highlight | 9d4857e114b7000d94232d83187ad142961c678a | 0.0.0 | BSD |
| diff | textmate/diff.tmbundle | https://github.com/textmate/diff.tmbundle | 0593bb775eab1824af97ef2172fd38822abd97d7 | 0.0.0 | TextMate Bundle License |
| docker | language-docker | https://github.com/moby/moby | abd39744c6f3ed854500e423f5fabf952165161f | 0.0.0 | Apache2 |
| fsharp | ionide/ionide-fsgrammar | https://github.com/ionide/ionide-fsgrammar | e177bd7f9d3402f70d2f1fb42c74057ed1ccf6fa | 0.0.0 | MIT |
| git | textmate/git.tmbundle | https://github.com/textmate/git.tmbundle | 5870cf3f8abad3a6637bdf69250b5d2ded427dc4 | 0.0.0 | MIT |
| git | textmate/diff.tmbundle | https://github.com/textmate/diff.tmbundle | 0593bb775eab1824af97ef2172fd38822abd97d7 | 0.0.0 | TextMate Bundle License |
| go | better-go-syntax | https://github.com/jeff-hykin/better-go-syntax/  | 54ff898316f8647d77ffcf83880a9556445326f1 | 1.0.0 | MIT |
| groovy | textmate/groovy.tmbundle | https://github.com/textmate/groovy.tmbundle | 85d8f7c97ae473ccb9473f6c8d27e4ec957f4be1 | 0.0.0 | TextMate Bundle License |
| handlebars | daaain/Handlebars | https://github.com/daaain/Handlebars | 85a153a6f759df4e8da7533e1b3651f007867c51 | 1.8.0 | MIT |
| hlsl | shaders-tmLanguage | https://github.com/tgjones/shaders-tmLanguage | 87c0dca3a39170dbd7ee7e277db4f915fb2de14a | 0.1.0 | MIT |
| html | textmate/html.tmbundle | https://github.com/textmate/html.tmbundle | 0c3d5ee54de3a993f747f54186b73a4d2d3c44a2 | 0.0.0 | TextMate Bundle License |
| ini | textmate/ini.tmbundle | https://github.com/textmate/ini.tmbundle | 2af0cbb0704940f967152616f2f1ff0aae6287a6 | 0.0.0 | TextMate Bundle License |
| java | atom/language-java | https://github.com/atom/language-java | 29f977dc42a7e2568b39bb6fb34c4ef108eb59b3 | 0.32.1 | MIT |
| javascript | microsoft/TypeScript-TmLanguage | https://github.com/microsoft/TypeScript-TmLanguage | 3133e3d914db9a2bb8812119f9273727a305f16b | 0.0.1 | MIT |
| javascript | textmate/javascript.tmbundle | https://github.com/textmate/javascript.tmbundle | fccf0af0c95430a42e1bf98f0c7a4723a53283e7 | 0.0.0 | TextMate Bundle License |
| json | microsoft/vscode-JSON.tmLanguage | https://github.com/microsoft/vscode-JSON.tmLanguage | 9bd83f1c252b375e957203f21793316203f61f70 | 0.0.0 | MIT |
| julia | JuliaEditorSupport/atom-language-julia | https://github.com/JuliaEditorSupport/atom-language-julia | 7b7801f41ce4ac1303bd17e057dbe677e24f597f | 0.22.1 | MIT |
| latex | jlelong/vscode-latex-basics | https://github.com/jlelong/vscode-latex-basics | 7b08daed22963695616ef432c9d027427da5f450 | 1.3.0 | MIT |
| less | language-less | https://github.com/atom/language-less | 87d4d59e8de6796b506b81a16e1dc1fafc99d30f | 0.34.2 | MIT |
| log | vscode-logfile-highlighter | https://github.com/emilast/vscode-logfile-highlighter | 8acba9307254d1887ac770057767698c82d926c6 | 2.15.0 | MIT |
| lua | sumneko/lua.tmbundle | https://github.com/sumneko/lua.tmbundle | bc74f9230c3f07c0ecc1bc1727ad98d9e70aff5b | 1.0.0 | TextMate Bundle License |
| make | fadeevab/make.tmbundle | https://github.com/fadeevab/make.tmbundle | ef0c485afc66445a6cf184dc34f7744306304f1f | 0.0.0 | TextMate Bundle License |
| markdownbasics | textmate/markdown.tmbundle | https://github.com/textmate/markdown.tmbundle | 11cf764606cb2cde54badb5d0e5a0758a8871c4b | 0.0.0 | TextMate Bundle License |
| markdownbasics | microsoft/vscode-markdown-tm-grammar | https://github.com/microsoft/vscode-markdown-tm-grammar | a612b96d62aa1ce305c4a55dc9d577316fab39da | 1.0.0 | MIT |
| markdownmath | James-Yu/LaTeX-Workshop | https://github.com/James-Yu/LaTeX-Workshop | e4cd86f1731546c2cdde0cc93717ca3fec2da0ba | 8.19.1 | MIT |
| objectivec | jeff-hykin/cpp-textmate-grammar | https://github.com/jeff-hykin/cpp-textmate-grammar | bc7dedd28eebe52b374744d3fb34d77ff441569e | 1.12.11 | MIT |
| pascal | AnsonYeung/vscode-pascal-language-basics | https://github.com/AnsonYeung/vscode-pascal-language-basics | 5faf4d487e08fb410f19b23562f9a3cd01f4d86b | 0.1.0 | MIT |
| perl | textmate/perl.tmbundle | https://github.com/textmate/perl.tmbundle | a85927a902d6e5d7805f56a653f324d34dfad53a | 0.0.0 | TextMate Bundle License |
| php | language-php | https://github.com/atom/language-php | 4cdf06a944a3b3c8884a6085c6adc6b246911646 | 0.46.2 | MIT |
| powershell | PowerShell/EditorSyntax | https://github.com/PowerShell/EditorSyntax | 742f0b5d4b60f5930c0b47fcc1f646860521296e | 1.0.0 | MIT |
| pug | davidrios/pug-tmbundle | https://github.com/davidrios/pug-tmbundle | e67e895f6fb64932aa122e471000fa55d826bff6 | 0.0.0 | MIT |
| python | MagicStack/MagicPython | https://github.com/MagicStack/MagicPython | c9b3409deb69acec31bbf7913830e93a046b30cc | 1.1.1 | MIT |
| r | Ikuyadeu/vscode-R | https://github.com/Ikuyadeu/vscode-R | ff60e426f66503f3c9533c7a62a8fd3f9f6c53df | 2.3.8 | MIT |
| razor | demyte/language-cshtml | https://github.com/demyte/language-cshtml | e6e54d5a86a28cc1e44609a32aaa10a244cd3f81 | 0.3.0 | MIT |
| ruby | textmate/ruby.tmbundle | https://github.com/textmate/ruby.tmbundle | efcb8941c701343f1b2e9fb105c678152fea6892 | 0.0.0 | TextMate Bundle License |
| rust | rust-syntax | https://github.com/dustypomerleau/rust-syntax | 20462d50ff97338f42c6b64c3f421c634fd60734 | 0.5.0 | MIT |
| scss | atom/language-sass | https://github.com/atom/language-sass | f52ab12f7f9346cc2568129d8c4419bd3d506b47 | 0.62.1 | MIT |
| shaderlab | shaders-tmLanguage | https://github.com/tgjones/shaders-tmLanguage | c72c8b39380ba5a86c58ceed053b5d965ebf38b3 | 0.1.0 | MIT |
| shellscript | atom/language-shellscript | https://github.com/atom/language-shellscript | 4f8d7bb5cc4d1643674551683df10fe552dd5a6f | 0.28.2 | MIT |
| sql | microsoft/vscode-mssql | https://github.com/microsoft/vscode-mssql | b8b58864526c048002b7c3964bdac8aac3713bd9 | 1.16.0 | MIT |
| swift | vscode-swift | https://github.com/owensd/vscode-swift | cec27af6662e3799120b208e64483efdfe5521f5 | 0.0.1 | MIT |
| swift | freebroccolo/atom-language-swift | https://github.com/freebroccolo/atom-language-swift | d8f4ed1f79cbb4d5d215e7a68fa8cc6b618e16e0 | 0.0.0 | MIT |
| typescriptbasics | TypeScript-TmLanguage | https://github.com/microsoft/TypeScript-TmLanguage | 634a12f4fa2b2843c83353c0a395852c3a0c04c4 | 1.0.0 | MIT |
| typst | Myriad-Dreamin/tinymist | https://github.com/Myriad-Dreamin/tinymist | c2aa453af444a98de34b9bc8533dd937bac87bc9 | 0.12.18 | Apache-2.0 |
| vb | textmate/asp.vb.net.tmbundle | https://github.com/textmate/asp.vb.net.tmbundle | 72d44550b3286d0382d7be0624140cf97857ff69 | 0.0.0 | TextMate Bundle License |
| x86asm | Universal-Assembly-Syntax-Highlighting | https://github.com/haxo-games/Universal-Assembly-Syntax-Highlighting | None | 1.0.0 | MIT |
| xml | atom/language-xml | https://github.com/atom/language-xml | 7bc75dfe779ad5b35d9bf4013d9181864358cb49 | 0.35.2 | MIT |
| yaml | textmate/yaml.tmbundle | https://github.com/textmate/yaml.tmbundle | e54ceae3b719506dba7e481a77cea4a8b576ae46 | 0.0.0 | TextMate Bundle License |

## mattneub/AsciiDoc-TextMate-2.tmbundle (MIT)

Used by: asciidoc

```text
Copyright (c) Matt Neuburg

Probably MIT (http://choosealicense.com/licenses/mit/).
This seems closest to the Markdown bundle license which is what I would want to imitate.
Do what you want with it, don't pretend you wrote it if you didn't, and good luck to you.
https://github.com/mattneub/AsciiDoc-TextMate-2.tmbundle/issues/2#issuecomment-72376749
```

## textmate/c.tmbundle (TextMate Bundle License)

Used by: cpp

```text
Copyright (c) textmate-c.tmbundle authors

If not otherwise specified (see below), files in this repository fall under the following license:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information,
or files where an accompanying file exists (in the same directory) with a "-license" suffix added
to the base-name name of the original file, and an extension of txt, html, or similar. For example
"tidy" is accompanied by "tidy-license.txt".
```

## atom/language-css (GitHub License)

Used by: css

```text
Copyright (c) 2014 GitHub Inc.

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

--------------------------------------------------------------------

This package was derived from a TextMate bundle located at
https://github.com/textmate/css.tmbundle and distributed under the following
license, located in `README.mdown`:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.
```

## dart-lang/dart-syntax-highlight (BSD)

Used by: dart

```text
Copyright 2020, the Dart project authors.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

    * Redistributions of source code must retain the above copyright
    notice, this list of conditions and the following disclaimer.
    * Redistributions in binary form must reproduce the above
    copyright notice, this list of conditions and the following
    disclaimer in the documentation and/or other materials provided
    with the distribution.
    * Neither the name of Google LLC nor the names of its
    contributors may be used to endorse or promote products derived
    from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

## textmate/diff.tmbundle (TextMate Bundle License)

Used by: diff, git

```text
Copyright (c) textmate-diff.tmbundle project authors

If not otherwise specified (see below), files in this repository fall under the following license:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information,
or files where an accompanying file exists (in the same directory) with a "-license" suffix added
to the base-name name of the original file, and an extension of txt, html, or similar. For example
"tidy" is accompanied by "tidy-license.txt".
```

## textmate/git.tmbundle (MIT)

Used by: git

```text
Copyright (c) 2008 Tim Harper

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the"
Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

## textmate/groovy.tmbundle (TextMate Bundle License)

Used by: groovy

```text
Copyright (c) textmate-groovy.tmbundle project authors

If not otherwise specified (see below), files in this repository fall under the following license:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information,
or files where an accompanying file exists (in the same directory) with a "-license" suffix added
to the base-name name of the original file, and an extension of txt, html, or similar. For example
"tidy" is accompanied by "tidy-license.txt".
```

## daaain/Handlebars (MIT)

Used by: handlebars

```text
-- Credits

Adapted from the great sublime-text-handlebars package by Nicholas Westlake.

Thanks a lot to all the generous contributors (in alphabetical order): @bittersweetryan, @bradcliffe, @calumbrodie, @duncanbeevers, @hlvnst, @jonschlinkert, @Krutius, @samselikoff, @utkarshkukreti, @zeppelin

-- License

(The MIT License)

Copyright (c) daaain/Handlebars project authors

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the 'Software'), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED 'AS IS', WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

## textmate/html.tmbundle (TextMate Bundle License)

Used by: html

```text
Copyright (c) textmate-html.tmbundle project authors

If not otherwise specified (see below), files in this repository fall under the following license:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information,
or files where an accompanying file exists (in the same directory) with a "-license" suffix added
to the base-name name of the original file, and an extension of txt, html, or similar. For example
"tidy" is accompanied by "tidy-license.txt".
```

## textmate/ini.tmbundle (TextMate Bundle License)

Used by: ini

```text
Copyright (c) textmate-ini.tmbundle project authors

If not otherwise specified (see below), files in this folder fall under the following license: 

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information, 
or files where an accompanying file exists (in the same directory) with a "-license" suffix added 
to the base-name name of the original file, and an extension of txt, html, or similar. For example 
"tidy" is accompanied by "tidy-license.txt".
```

## textmate/javascript.tmbundle (TextMate Bundle License)

Used by: javascript

```text
Copyright (c) textmate-javascript.tmbundle project authors

If not otherwise specified (see below), files in this repository fall under the following license:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information,
or files where an accompanying file exists (in the same directory) with a "-license" suffix added
to the base-name name of the original file, and an extension of txt, html, or similar. For example
"tidy" is accompanied by "tidy-license.txt".
```

## jlelong/vscode-latex-basics (MIT)

Used by: latex

```text
Copyright (c) vscode-latex-basics authors

If not otherwise specified (see below), files in this repository fall under the MIT License


The file syntaxes/LaTeX.tmLanguage.json is based on https://github.com/textmate/latex.tmbundle/blob/master/Syntaxes/LaTeX.plist
but has been largely modified. The original file falls under the following license

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

The file syntaxes/markdown-latex-combined.tmLanguage.json is generated from the Markdown grammar
included in VSCode and falls under the license described in markdown-latex-combined-license.txt.

The file syntaxes/cpp-grammar-bailout.tmLanguage.json is generated from https://github.com/jeff-hykin/better-cpp-syntax
and falls under the license described in cpp-bailout-license.txt.
```

## sumneko/lua.tmbundle (TextMate Bundle License)

Used by: lua

```text
Copyright (c) sumneko-lua.tmbundle project authors

If not otherwise specified (see below), files in this repository fall under the following license:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information,
or files where an accompanying file exists (in the same directory) with a "-license" suffix added
to the base-name name of the original file, and an extension of txt, html, or similar. For example
"tidy" is accompanied by "tidy-license.txt".
```

## fadeevab/make.tmbundle (TextMate Bundle License)

Used by: make

```text
Copyright (c) textmate-make.tmbundle project authors

If not otherwise specified (see below), files in this repository fall under the following license:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information,
or files where an accompanying file exists (in the same directory) with a "-license" suffix added
to the base-name name of the original file, and an extension of txt, html, or similar. For example
"tidy" is accompanied by "tidy-license.txt".
```

## textmate/markdown.tmbundle (TextMate Bundle License)

Used by: markdownbasics

```text
Copyright (c) markdown.tmbundle authors

If not otherwise specified (see below), files in this repository fall under the following license:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information,
or files where an accompanying file exists (in the same directory) with a "-license" suffix added
to the base-name name of the original file, and an extension of txt, html, or similar. For example
"tidy" is accompanied by "tidy-license.txt".
```

## textmate/perl.tmbundle (TextMate Bundle License)

Used by: perl

```text
Copyright (c) textmate-perl.tmbundle project authors

If not otherwise specified (see below), files in this repository fall under the following license:

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information,
or files where an accompanying file exists (in the same directory) with a "-license" suffix added
to the base-name name of the original file, and an extension of txt, html, or similar. For example
"tidy" is accompanied by "tidy-license.txt".
```

## textmate/ruby.tmbundle (TextMate Bundle License)

Used by: ruby

```text
Copyright (c) textmate-ruby.tmbundle project authors

If not otherwise specified (see below), files in this folder fall under the following license: 

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information, 
or files where an accompanying file exists (in the same directory) with a "-license" suffix added 
to the base-name name of the original file, and an extension of txt, html, or similar. For example 
"tidy" is accompanied by "tidy-license.txt".
```

## vscode-swift (MIT)

Used by: swift

```text
The MIT License (MIT)

Copyright (c) 2015 David Owens II

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

## freebroccolo/atom-language-swift (MIT)

Used by: swift

```text
The MIT License (MIT)

Copyright (c) 2014 Darin Morrison

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

## textmate/asp.vb.net.tmbundle (TextMate Bundle License)

Used by: vb

```text
Copyright (c) textmate-asp.vb.net.tmbundle project authors

If not otherwise specified (see below), files in this folder fall under the following license: 

Permission to copy, use, modify, sell and distribute this
software is granted. This software is provided "as is" without
express or implied warranty, and with no claim as to its
suitability for any purpose.

An exception is made for files in readable text which contain their own license information, 
or files where an accompanying file exists (in the same directory) with a "-license" suffix added 
to the base-name name of the original file, and an extension of txt, html, or similar. For example 
"tidy" is accompanied by "tidy-license.txt".
```

## textmate/yaml.tmbundle (TextMate Bundle License)

Used by: yaml

```text
Copyright (c) 2015 FichteFoll <fichtefoll2@googlemail.com>

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

