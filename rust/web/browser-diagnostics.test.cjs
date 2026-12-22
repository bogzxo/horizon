'use strict';
const assert=require('node:assert/strict');
const {test}=require('node:test');
const {classify,preference}=require('./browser-diagnostics.cjs');
const url='http://127.0.0.1:1234/example/example.js';
const source='  const ret = arg0.requestAdapter(arg1);';
function report(text=preference) {
    return {platform:'win32', warnings:[text], errors:[],
        warningDetails:[{text,location:{url,lineNumber:0}}],
        browserWarnings:[{text,url,lineNumber:0,source:'rendering'}]};
}
test('exact Windows rendering warning retains the strict warning',()=>{
    const r=report();
    assert.equal(classify(r,url,source).assessment,'observed-with-windows-warning');
    assert.equal(r.errors.length,0);
    assert.equal(r.warnings.length,1);
});
for(const text of [preference+' ', 'prefix '+preference, preference.toLowerCase(),
    'ScriptProcessorNode is deprecated', 'WebGPU validation error', 'GPU device lost']) {
    test('fatal warning '+text,()=>assert.equal(classify(report(text),url,source).assessment,'blocked'));
}
for(const [name,change] of Object.entries({
    platform:r=>r.platform='linux', console:r=>r.browserWarnings[0].source='javascript',
    missing:r=>r.browserWarnings=[], differentLine:r=>r.browserWarnings[0].lineNumber++,
    unpaired:r=>r.browserWarnings.push({...r.browserWarnings[0]}),
    gpu:r=>r.gpuErrors=['invalid pipeline'], assertion:r=>r.errors.push('unexpected texture'),
    extra:r=>r.warnings.push('another warning')
})) test(name,()=>{
    const r=report();
    change(r);
    assert.equal(classify(r,url,source).assessment,'blocked');
});
test('bundle and actual requestAdapter call must both match',()=>{
    assert.equal(classify(report(),url+'x',source).assessment,'blocked');
    assert.equal(classify(report(),url,'console.warn(message);').assessment,'blocked');
});
