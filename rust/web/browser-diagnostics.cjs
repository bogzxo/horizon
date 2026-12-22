'use strict';
const preference = 'The powerPreference option is currently ignored when calling requestAdapter() on Windows. See https://crbug.com/369219127';

// The strict runner always fails on warnings. A separate diagnostic reading
// requires independent DevTools attribution to the exact generated call site.
function classify(result, bundleUrl, source) {
    const pending = [...result.browserWarnings];
    const lines = source.split(/\r?\n/);
    let ignoredPreference = 0;
    const fatal = [];
    for (const {text,location} of result.warningDetails) {
        const i = pending.findIndex(w => w.source === 'rendering' && w.text === text &&
            w.url === location.url && w.lineNumber === location.lineNumber);
        if (result.platform === 'win32' && text === preference && i >= 0 &&
            location.url === bundleUrl && Number.isInteger(location.lineNumber) &&
            /^\s*const ret = arg0\.requestAdapter\(arg1\);\s*$/.test(lines[location.lineNumber])) {
            ignoredPreference++;
            pending.splice(i,1);
        } else fatal.push(text);
    }
    const issues = [...result.errors];
    const blocked = issues.length || fatal.length || pending.length || result.gpuErrors?.length ||
        result.warnings.length !== ignoredPreference;
    return {ignoredPreference, fatal, unmatchedLogEntries:pending, issues,
        assessment:blocked ? 'blocked' : ignoredPreference ? 'observed-with-windows-warning' : 'clean'};
}
module.exports={classify,preference};
