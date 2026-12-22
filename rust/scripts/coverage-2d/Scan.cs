// Source scanner for scripts/coverage-2d.ps1. Loaded with Add-Type, so it is written in C# 5 (Windows PowerShell 5.1).
// It reads text only: it never runs, builds or loads the code it reads.
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;

namespace Coverage2D
{
    public sealed class CsTest
    {
        public string Class;
        public string Method;
        public string Kind;      // Fact or Theory
        public int Rows;         // InlineData rows for a Theory, 1 otherwise
        public bool Dynamic;     // a Theory fed by MemberData or ClassData: the row count is unknown
        public bool Skipped;     // Skip = "..." on the attribute
        public int Line;
        public int Asserts;
        public string[] Literals;
    }

    public sealed class RsTest
    {
        public string Modules;   // inline module path, "a::b" or ""
        public string Name;
        public string Kind;      // test, wasm_bindgen_test, tokio_test
        public bool Ignored;
        public string IgnoreReason;
        public bool ShouldPanic;
        public string Cfg;       // a cfg attribute on the function, if any
        public int Line;
        public int Asserts;
        public string[] Literals;
    }

    public sealed class CsType
    {
        public string Kind;      // class, struct, enum, interface, record, delegate
        public string Name;
        public string Visibility;
        public int Line;
    }

    public sealed class RsDecl
    {
        public string Kind;      // fn, struct, enum, trait, type, const, static, mod
        public string Name;
        public bool Pub;
        public bool InTest;
        public int Line;
    }

    public static class Scan
    {
        // ---- masking -------------------------------------------------------------------------------------------

        /// <summary>Copy of the text with comments and the insides of string and char literals blanked, same length,
        /// newlines kept. Structure (braces, keywords) can then be searched without tripping on text.</summary>
        public static char[] Mask(string s, bool rust)
        {
            char[] o = s.ToCharArray();
            int n = o.Length;
            int i = 0;
            while (i < n)
            {
                char c = o[i];
                if (c == '/' && i + 1 < n && o[i + 1] == '/')
                {
                    while (i < n && o[i] != '\n') { o[i] = ' '; i++; }
                    continue;
                }
                if (c == '/' && i + 1 < n && o[i + 1] == '*')
                {
                    int depth = 1;
                    o[i] = ' '; o[i + 1] = ' '; i += 2;
                    while (i < n && depth > 0)
                    {
                        if (o[i] == '/' && i + 1 < n && o[i + 1] == '*' && rust) { depth++; o[i] = ' '; o[i + 1] = ' '; i += 2; continue; }
                        if (o[i] == '*' && i + 1 < n && o[i + 1] == '/') { depth--; o[i] = ' '; o[i + 1] = ' '; i += 2; continue; }
                        if (o[i] != '\n') o[i] = ' ';
                        i++;
                    }
                    continue;
                }
                if (rust && c == 'r' && i + 1 < n && (o[i + 1] == '"' || o[i + 1] == '#') && (i == 0 || !IsIdent(o[i - 1])))
                {
                    int j = i + 1; int hashes = 0;
                    while (j < n && o[j] == '#') { hashes++; j++; }
                    if (j < n && o[j] == '"')
                    {
                        j++;
                        int start = j;
                        while (j < n)
                        {
                            if (o[j] == '"')
                            {
                                int k = j + 1; int h = 0;
                                while (k < n && h < hashes && o[k] == '#') { h++; k++; }
                                if (h == hashes) { for (int x = start; x < j; x++) if (o[x] != '\n') o[x] = ' '; j = k; break; }
                            }
                            j++;
                        }
                        i = j;
                        continue;
                    }
                }
                if (!rust && c == '"' && i + 2 < n && o[i + 1] == '"' && o[i + 2] == '"')
                {
                    // C# raw string literal """ ... """
                    int q = 3;
                    while (i + q < n && o[i + q] == '"') q++;
                    int j = i + q;
                    while (j < n)
                    {
                        if (o[j] == '"')
                        {
                            int k = j; while (k < n && o[k] == '"') k++;
                            if (k - j >= q) { for (int x = i + q; x < j; x++) if (o[x] != '\n') o[x] = ' '; j = k; break; }
                            j = k; continue;
                        }
                        j++;
                    }
                    i = j;
                    continue;
                }
                if (!rust && c == '@' && i + 1 < n && o[i + 1] == '"')
                {
                    int j = i + 2;
                    while (j < n)
                    {
                        if (o[j] == '"') { if (j + 1 < n && o[j + 1] == '"') { o[j] = ' '; o[j + 1] = ' '; j += 2; continue; } break; }
                        if (o[j] != '\n') o[j] = ' ';
                        j++;
                    }
                    i = j + 1;
                    continue;
                }
                if (!rust && (c == '$') && i + 1 < n && (o[i + 1] == '"' || (o[i + 1] == '@' && i + 2 < n && o[i + 2] == '"') || (o[i + 1] == '$')))
                {
                    // interpolated: blank like a normal string, braces inside do not count
                    int j = i + 1;
                    bool verbatim = false;
                    while (j < n && (o[j] == '$' || o[j] == '@')) { if (o[j] == '@') verbatim = true; j++; }
                    if (j < n && o[j] == '"')
                    {
                        j++;
                        while (j < n)
                        {
                            if (!verbatim && o[j] == '\\' && j + 1 < n) { o[j] = ' '; if (o[j + 1] != '\n') o[j + 1] = ' '; j += 2; continue; }
                            if (o[j] == '"') { if (verbatim && j + 1 < n && o[j + 1] == '"') { o[j] = ' '; o[j + 1] = ' '; j += 2; continue; } break; }
                            if (o[j] != '\n') o[j] = ' ';
                            j++;
                        }
                        i = j + 1;
                        continue;
                    }
                }
                if (c == '"')
                {
                    int j = i + 1;
                    while (j < n)
                    {
                        if (o[j] == '\\' && j + 1 < n) { o[j] = ' '; if (o[j + 1] != '\n') o[j + 1] = ' '; j += 2; continue; }
                        if (o[j] == '"') break;
                        if (o[j] != '\n') o[j] = ' ';
                        j++;
                    }
                    i = j + 1;
                    continue;
                }
                if (c == '\'')
                {
                    // char literal, or a Rust lifetime
                    if (i + 2 < n && o[i + 1] == '\\')
                    {
                        int j = i + 2;
                        while (j < n && o[j] != '\'' && o[j] != '\n') { o[j] = ' '; j++; }
                        o[i + 1] = ' ';
                        i = j + 1;
                        continue;
                    }
                    if (i + 2 < n && o[i + 2] == '\'' )
                    {
                        o[i + 1] = ' ';
                        i += 3;
                        continue;
                    }
                }
                i++;
            }
            return o;
        }

        static bool IsIdent(char c) { return char.IsLetterOrDigit(c) || c == '_'; }

        static int[] LineStarts(string s)
        {
            List<int> l = new List<int>();
            l.Add(0);
            for (int i = 0; i < s.Length; i++) if (s[i] == '\n') l.Add(i + 1);
            return l.ToArray();
        }

        static int LineOf(int[] starts, int pos)
        {
            int lo = 0, hi = starts.Length - 1;
            while (lo < hi)
            {
                int mid = (lo + hi + 1) / 2;
                if (starts[mid] <= pos) lo = mid; else hi = mid - 1;
            }
            return lo + 1;
        }

        /// <summary>Index of the brace that closes the one at open, in masked text, or -1.</summary>
        static int Close(char[] m, int open)
        {
            int depth = 0;
            for (int i = open; i < m.Length; i++)
            {
                if (m[i] == '{') depth++;
                else if (m[i] == '}') { depth--; if (depth == 0) return i; }
            }
            return -1;
        }

        // ---- literals and assertions ----------------------------------------------------------------------------

        static readonly Regex NumberRx = new Regex(@"(?<![\w.])(0[xX][0-9a-fA-F_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)(?:[uUlLfFdDmM]|u8|u16|u32|u64|u128|usize|i8|i16|i32|i64|i128|isize|f32|f64)*(?![\w])", RegexOptions.Compiled);
        static readonly Regex StrRx = new Regex("\"((?:[^\"\\\\\\n]|\\\\.)*)\"", RegexOptions.Compiled);

        /// <summary>The literals of a body that say something: numbers other than 0, 1, 2 and strings of three characters or more.
        /// Numbers are written the same way on both sides (hex read, floats in round trip form). Used to compare what a C# test
        /// and a Rust test feed and expect, not to prove they are equal.</summary>
        public static string[] Literals(string body, bool rust)
        {
            char[] m = Mask(body, rust);
            string masked = new string(m);
            HashSet<string> set = new HashSet<string>();
            foreach (Match x in NumberRx.Matches(masked))
            {
                string t = x.Groups[1].Value.Replace("_", "");
                double d;
                if (t.StartsWith("0x") || t.StartsWith("0X"))
                {
                    long v;
                    if (!long.TryParse(t.Substring(2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out v)) continue;
                    d = v;
                }
                else if (!double.TryParse(t, NumberStyles.Float, CultureInfo.InvariantCulture, out d)) continue;
                if (d == 0 || d == 1 || d == 2) continue;
                set.Add("n:" + d.ToString("R", CultureInfo.InvariantCulture));
            }
            // strings: read from the original text where the masked text still has the quotes in place
            foreach (Match x in StrRx.Matches(StripComments(body, rust)))
            {
                string v = x.Groups[1].Value;
                if (v.Length >= 3) set.Add("s:" + v.ToLowerInvariant());
            }
            string[] arr = new string[set.Count];
            set.CopyTo(arr);
            Array.Sort(arr, StringComparer.Ordinal);
            return arr;
        }

        static string StripComments(string s, bool rust)
        {
            char[] m = Mask(s, rust);
            // keep literals: put the original characters back wherever the mask blanked a string interior but not a comment
            StringBuilder sb = new StringBuilder(s.Length);
            // simple approach: blank only comment text by re-running a comment-only pass
            int n = s.Length; int i = 0;
            while (i < n)
            {
                char c = s[i];
                if (c == '"')
                {
                    int j = i + 1;
                    sb.Append(c);
                    while (j < n)
                    {
                        sb.Append(s[j]);
                        if (s[j] == '\\' && j + 1 < n) { sb.Append(s[j + 1]); j += 2; continue; }
                        if (s[j] == '"') break;
                        j++;
                    }
                    i = j + 1;
                    continue;
                }
                if (c == '/' && i + 1 < n && s[i + 1] == '/') { while (i < n && s[i] != '\n') i++; continue; }
                if (c == '/' && i + 1 < n && s[i + 1] == '*')
                {
                    i += 2;
                    while (i + 1 < n && !(s[i] == '*' && s[i + 1] == '/')) i++;
                    i += 2;
                    continue;
                }
                sb.Append(c); i++;
            }
            return sb.ToString();
        }

        static readonly Regex CsAssertRx = new Regex(@"\b(?:Assert|Should)\s*\.\s*\w+|\.Should\(\)|\bThrows(?:Async)?<", RegexOptions.Compiled);
        static readonly Regex RsAssertRx = new Regex(@"\bassert(?:_eq|_ne|_matches)?!|\bdebug_assert(?:_eq|_ne)?!|\bpanic!|\bunreachable!", RegexOptions.Compiled);

        // ---- C# tests -------------------------------------------------------------------------------------------

        static readonly Regex ClassRx = new Regex(@"\b(?:class|record\s+class|record|struct)\s+(\w+)", RegexOptions.Compiled);
        static readonly Regex FactRx = new Regex(@"\[\s*(Fact|Theory|SkippableFact|SkippableTheory)\b([^\]]*)\]", RegexOptions.Compiled);
        static readonly Regex MethodRx = new Regex(@"\b(?:public|internal)\s+(?:static\s+)?(?:async\s+)?(?:void|Task|ValueTask)\s+(\w+)\s*(?:<[^>]*>)?\s*\(", RegexOptions.Compiled);

        public static List<CsTest> CSharpTests(string text)
        {
            List<CsTest> list = new List<CsTest>();
            char[] mc = Mask(text, false);
            string m = new string(mc);
            int[] starts = LineStarts(text);

            // class extents
            List<KeyValuePair<string, int[]>> classes = new List<KeyValuePair<string, int[]>>();
            foreach (Match c in ClassRx.Matches(m))
            {
                int brace = m.IndexOf('{', c.Index);
                int semi = m.IndexOf(';', c.Index);
                if (brace < 0 || (semi >= 0 && semi < brace)) continue;
                int close = Close(mc, brace);
                if (close < 0) continue;
                classes.Add(new KeyValuePair<string, int[]>(c.Groups[1].Value, new int[] { brace, close }));
            }

            foreach (Match f in FactRx.Matches(m))
            {
                int after = f.Index + f.Length;
                // attributes between this one and the method: count rows
                Match mm = MethodRx.Match(m, after);
                if (!mm.Success) continue;
                int between = mm.Index - after;
                if (between > 1500) continue;
                string gap = m.Substring(after, between);
                int rows = 1; bool dyn = false;
                string kind = f.Groups[1].Value.Replace("Skippable", "");
                if (kind == "Theory")
                {
                    // [InlineData] sit before or after the Theory attribute; look at the run of attributes around it
                    int before = f.Index;
                    int s2 = before;
                    string back = m.Substring(Math.Max(0, before - 1500), Math.Min(1500, before));
                    int cut = back.LastIndexOf("}");
                    int cut2 = back.LastIndexOf(";");
                    int cutAt = Math.Max(cut, cut2);
                    string region = (cutAt >= 0 ? back.Substring(cutAt + 1) : back) + f.Value + gap;
                    int inl = Regex.Matches(region, @"\[\s*InlineData\b").Count;
                    dyn = Regex.IsMatch(region, @"\[\s*(MemberData|ClassData)\b");
                    rows = inl > 0 ? inl : 1;
                    if (inl == 0 && !dyn) rows = 1;
                }
                bool skipped = f.Groups[2].Value.IndexOf("Skip", StringComparison.Ordinal) >= 0;
                // body
                int paren = mm.Index + mm.Length - 1;
                int bodyOpen = -1;
                int depth = 0;
                for (int i = paren; i < mc.Length; i++)
                {
                    if (mc[i] == '(') depth++;
                    else if (mc[i] == ')') { depth--; if (depth == 0) { bodyOpen = i + 1; break; } }
                }
                if (bodyOpen < 0) continue;
                int brace = -1;
                for (int i = bodyOpen; i < mc.Length; i++)
                {
                    if (mc[i] == '{') { brace = i; break; }
                    if (mc[i] == ';') break;
                    if (mc[i] == '=' && i + 1 < mc.Length && mc[i + 1] == '>') { brace = -2; break; }
                }
                string body = "";
                if (brace >= 0)
                {
                    int close = Close(mc, brace);
                    if (close > brace) body = text.Substring(brace, close - brace + 1);
                }
                else if (brace == -2)
                {
                    int semi = m.IndexOf(';', bodyOpen);
                    if (semi > 0) body = text.Substring(bodyOpen, semi - bodyOpen);
                }
                string cls = "";
                int bestSpan = int.MaxValue;
                foreach (KeyValuePair<string, int[]> c in classes)
                {
                    if (c.Value[0] < mm.Index && mm.Index < c.Value[1] && c.Value[1] - c.Value[0] < bestSpan)
                    {
                        cls = c.Key; bestSpan = c.Value[1] - c.Value[0];
                    }
                }
                CsTest t = new CsTest();
                t.Class = cls; t.Method = mm.Groups[1].Value; t.Kind = kind; t.Rows = rows; t.Dynamic = dyn; t.Skipped = skipped;
                t.Line = LineOf(starts, mm.Index);
                t.Asserts = CsAssertRx.Matches(new string(Mask(body, false))).Count;
                t.Literals = Literals(body, false);
                list.Add(t);
            }
            return list;
        }

        // ---- Rust tests -----------------------------------------------------------------------------------------

        static readonly Regex ModRx = new Regex(@"\bmod\s+(\w+)\s*\{", RegexOptions.Compiled);
        static readonly Regex RsTestAttrRx = new Regex(@"#\[\s*((?:tokio::|wasm_bindgen_test::)?(?:test|wasm_bindgen_test))\s*(?:\([^\]]*\))?\s*\]", RegexOptions.Compiled);
        static readonly Regex RsFnRx = new Regex(@"\b(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(\w+)", RegexOptions.Compiled);

        public static List<RsTest> RustTests(string text)
        {
            List<RsTest> list = new List<RsTest>();
            char[] mc = Mask(text, true);
            string m = new string(mc);
            int[] starts = LineStarts(text);

            List<KeyValuePair<string, int[]>> mods = new List<KeyValuePair<string, int[]>>();
            foreach (Match x in ModRx.Matches(m))
            {
                int brace = m.IndexOf('{', x.Index);
                int close = Close(mc, brace);
                if (close > 0) mods.Add(new KeyValuePair<string, int[]>(x.Groups[1].Value, new int[] { brace, close }));
            }

            foreach (Match a in RsTestAttrRx.Matches(m))
            {
                Match fm = RsFnRx.Match(m, a.Index + a.Length);
                if (!fm.Success) continue;
                string gap = m.Substring(a.Index + a.Length, fm.Index - (a.Index + a.Length));
                // attributes between the test attribute and fn are #[...] only
                string probe = Regex.Replace(gap, @"#\[[^\]]*\]", "").Trim();
                if (probe.Length > 0) continue;
                // also attributes before the test attribute (ignore may come first)
                string frontOrig = text.Substring(Math.Max(0, a.Index - 400), Math.Min(400, a.Index));
                string gapOrig = text.Substring(a.Index + a.Length, fm.Index - (a.Index + a.Length));
                string attrs = frontOrig + gapOrig;
                RsTest t = new RsTest();
                t.Name = fm.Groups[1].Value;
                t.Kind = a.Groups[1].Value.Replace("tokio::", "tokio_").Replace("wasm_bindgen_test::", "");
                Match ig = Regex.Match(gapOrig + text.Substring(Math.Max(0, a.Index - 160), Math.Min(160, a.Index)), @"#\[\s*ignore\s*(?:=\s*""([^""]*)"")?\s*\]");
                // only count an ignore that sits just before this fn: look at the attribute run touching it
                string run = AttrRunBefore(text, fm.Index);
                Match ig2 = Regex.Match(run, @"#\[\s*ignore\s*(?:=\s*""([^""]*)"")?\s*(?:\(\s*""([^""]*)""\s*\))?\s*\]");
                t.Ignored = ig2.Success || Regex.IsMatch(run, @"cfg_attr\([^\]]*\bignore\b");
                t.IgnoreReason = ig2.Success ? (ig2.Groups[1].Success && ig2.Groups[1].Value.Length > 0 ? ig2.Groups[1].Value : ig2.Groups[2].Value) : "";
                t.ShouldPanic = Regex.IsMatch(run, @"#\[\s*should_panic");
                Match cfg = Regex.Match(run, @"#\[\s*cfg\(([^\]]*)\)\s*\]");
                t.Cfg = cfg.Success ? cfg.Groups[1].Value.Trim() : "";
                t.Line = LineOf(starts, fm.Index);
                // module chain, outermost first
                List<KeyValuePair<string, int[]>> chain = new List<KeyValuePair<string, int[]>>();
                foreach (KeyValuePair<string, int[]> md in mods)
                    if (md.Value[0] < fm.Index && fm.Index < md.Value[1]) chain.Add(md);
                chain.Sort(delegate(KeyValuePair<string, int[]> p, KeyValuePair<string, int[]> q) { return p.Value[0].CompareTo(q.Value[0]); });
                StringBuilder path = new StringBuilder();
                foreach (KeyValuePair<string, int[]> md in chain) { if (path.Length > 0) path.Append("::"); path.Append(md.Key); }
                t.Modules = path.ToString();
                // body
                int open = -1;
                for (int i = fm.Index + fm.Length; i < mc.Length; i++)
                {
                    if (mc[i] == '{') { open = i; break; }
                    if (mc[i] == ';') break;
                }
                string body = "";
                if (open >= 0)
                {
                    int close = Close(mc, open);
                    if (close > open) body = text.Substring(open, close - open + 1);
                }
                t.Asserts = RsAssertRx.Matches(new string(Mask(body, true))).Count;
                t.Literals = Literals(body, true);
                list.Add(t);
            }
            return list;
        }

        /// <summary>The run of #[...] attributes (and doc comments) that sits right in front of the item at pos.</summary>
        static string AttrRunBefore(string text, int pos)
        {
            int i = pos;
            // walk back over whitespace, attributes and comment lines
            int start = pos;
            while (true)
            {
                int j = i - 1;
                while (j >= 0 && char.IsWhiteSpace(text[j])) j--;
                if (j < 0) break;
                if (text[j] == ']')
                {
                    int depth = 0; int k = j;
                    while (k >= 0)
                    {
                        if (text[k] == ']') depth++;
                        else if (text[k] == '[') { depth--; if (depth == 0) break; }
                        k--;
                    }
                    if (k > 0 && text[k - 1] == '#') { start = k - 1; i = k - 1; continue; }
                    break;
                }
                // a comment line ends the run only if it is not just a comment
                int ls = text.LastIndexOf('\n', j);
                string line = text.Substring(ls + 1, j - ls).Trim();
                if (line.StartsWith("//")) { start = ls + 1; i = ls + 1; continue; }
                break;
            }
            return text.Substring(start, pos - start);
        }

        // ---- types and declarations ----------------------------------------------------------------------------

        static readonly Regex CsTypeRx = new Regex(@"^[ \t]*(?:\[[^\]\n]*\]\s*)*((?:(?:public|internal|private|protected|static|sealed|abstract|partial|readonly|unsafe|ref|file|new)\s+)*)(class|struct|enum|interface|record\s+struct|record\s+class|record|delegate\s+[\w<>\[\],\.? ]+?)\s+(\w+)", RegexOptions.Compiled | RegexOptions.Multiline);

        public static List<CsType> CSharpTypes(string text)
        {
            List<CsType> list = new List<CsType>();
            string m = new string(Mask(text, false));
            int[] starts = LineStarts(text);
            foreach (Match x in CsTypeRx.Matches(m))
            {
                string kind = Regex.Replace(x.Groups[2].Value, @"\s+", " ");
                string name = x.Groups[3].Value;
                if (kind.StartsWith("delegate")) kind = "delegate";
                string mods = x.Groups[1].Value;
                CsType t = new CsType();
                t.Kind = kind; t.Name = name; t.Line = LineOf(starts, x.Index);
                t.Visibility = mods.Contains("public") ? "public" : (mods.Contains("private") ? "private" : (mods.Contains("protected") ? "protected" : "internal"));
                list.Add(t);
            }
            return list;
        }

        static readonly Regex RsDeclRx = new Regex(@"^[ \t]*(?:#\[[^\]\n]*\]\s*)*(pub(?:\s*\([^)]*\))?\s+)?(?:(?:const|async|unsafe|extern\s+""[^""]*"")\s+)*(fn|struct|enum|trait|type|const|static|mod|union)\s+(\w+)", RegexOptions.Compiled | RegexOptions.Multiline);

        public static List<RsDecl> RustDecls(string text)
        {
            List<RsDecl> list = new List<RsDecl>();
            char[] mc = Mask(text, true);
            string m = new string(mc);
            int[] starts = LineStarts(text);
            // test regions: mod tests { } or #[cfg(test)]
            List<int[]> testSpans = new List<int[]>();
            foreach (Match x in Regex.Matches(m, @"#\[\s*cfg\(\s*test\s*\)\s*\]\s*(?:pub\s+)?mod\s+\w+\s*\{"))
            {
                int brace = m.IndexOf('{', x.Index + x.Length - 1);
                int close = Close(mc, brace);
                if (close > 0) testSpans.Add(new int[] { brace, close });
            }
            foreach (Match x in RsDeclRx.Matches(m))
            {
                RsDecl d = new RsDecl();
                d.Kind = x.Groups[2].Value; d.Name = x.Groups[3].Value;
                d.Pub = x.Groups[1].Success && x.Groups[1].Length > 0;
                d.Line = LineOf(starts, x.Index);
                foreach (int[] sp in testSpans) if (sp[0] < x.Index && x.Index < sp[1]) { d.InTest = true; break; }
                list.Add(d);
            }
            return list;
        }

        /// <summary>Every identifier-like word in the text, comments and strings included (case kept).</summary>
        public static void AllWords(string text, HashSet<string> set)
        {
            int n = text.Length; int i = 0;
            while (i < n)
            {
                char c = text[i];
                if (char.IsLetter(c) || c == '_')
                {
                    int j = i + 1;
                    while (j < n && (char.IsLetterOrDigit(text[j]) || text[j] == '_')) j++;
                    set.Add(text.Substring(i, j - i));
                    i = j;
                }
                else i++;
            }
        }

        /// <summary>Counts identifiers in code (comments and string contents do not count), apart by whether they sit in test code
        /// (a tests/ file, or a #[cfg(test)] module) or in production code.</summary>
        public static void Words(string text, bool testFile, Dictionary<string, int> prod, Dictionary<string, int> test)
        {
            char[] mc = Mask(text, true);
            string m = new string(mc);
            List<int[]> spans = new List<int[]>();
            foreach (Match x in Regex.Matches(m, @"#\[\s*cfg\(\s*test\s*\)\s*\]\s*(?:pub\s+)?mod\s+\w+\s*\{"))
            {
                int brace = x.Index + x.Length - 1;
                int close = Close(mc, brace);
                if (close > 0) spans.Add(new int[] { brace, close });
            }
            int n = mc.Length; int i = 0;
            while (i < n)
            {
                char c = mc[i];
                if (char.IsLetter(c) || c == '_')
                {
                    int j = i + 1;
                    while (j < n && (char.IsLetterOrDigit(mc[j]) || mc[j] == '_')) j++;
                    string w = new string(mc, i, j - i);
                    bool inTest = testFile;
                    if (!inTest) { for (int k = 0; k < spans.Count; k++) if (spans[k][0] < i && i < spans[k][1]) { inTest = true; break; } }
                    Dictionary<string, int> d = inTest ? test : prod;
                    int cur;
                    if (d.TryGetValue(w, out cur)) d[w] = cur + 1; else d[w] = 1;
                    i = j;
                }
                else if (char.IsDigit(c))
                {
                    while (i < n && (char.IsLetterOrDigit(mc[i]) || mc[i] == '_' || mc[i] == '.')) i++;
                }
                else i++;
            }
        }

        // ---- plain helpers for the script ----------------------------------------------------------------------

        /// <summary>Lower case letters and digits only: how method and function names are compared.</summary>
        public static string Norm(string s)
        {
            StringBuilder sb = new StringBuilder(s.Length);
            foreach (char c in s) if (char.IsLetterOrDigit(c)) sb.Append(char.ToLowerInvariant(c));
            return sb.ToString();
        }

        /// <summary>Share of the left literals that the right side also has.</summary>
        public static double Share(string[] left, string[] right)
        {
            if (left.Length == 0) return -1;
            HashSet<string> r = new HashSet<string>(right);
            int hit = 0;
            foreach (string l in left) if (r.Contains(l)) hit++;
            return (double)hit / left.Length;
        }

        public static int SharedCount(string[] left, string[] right)
        {
            HashSet<string> r = new HashSet<string>(right);
            int hit = 0;
            foreach (string l in left) if (r.Contains(l)) hit++;
            return hit;
        }
    }
}
