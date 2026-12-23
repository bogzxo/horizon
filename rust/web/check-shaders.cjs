// Gives the shaders of the 3D renderer to a real browser and lists what it refuses.
//
//   node check-shaders.cjs <file of write_the_shaders_of_a_browser> [program of another browser]
//
// Needs playwright-core and takes Edge. The browser is headless, has a profile of its own that is gone afterwards, and draws with a
// software adapter, so the graphics card is free for others. HORIZON_ADAPTER=card takes the real one.
const { chromium } = require('playwright-core');
const fs = require('node:fs');

async function check(shaders) {
    const adapter = await navigator.gpu?.requestAdapter();
    if (!adapter) return { error: 'no adapter' };
    const { vendor, architecture, description } = adapter.info;
    const device = await adapter.requestDevice();
    const refused = [];
    for (const { name, source, compute } of shaders) {
        device.pushErrorScope('validation');
        const module = device.createShaderModule({ label: name, code: source });
        const { messages } = await module.getCompilationInfo();
        await device.popErrorScope();
        const errors = messages.filter(m => m.type === 'error');
        for (const m of errors)
            refused.push({ name, line: m.lineNum, message: m.message, code: source.split('\n')[m.lineNum - 1]?.trim() });
        if (errors.length) continue;
        for (const entryPoint of compute) {
            try {
                await device.createComputePipelineAsync({ layout: 'auto', compute: { module, entryPoint } });
            } catch (e) {
                refused.push({ name, entry: entryPoint, message: `pipeline: ${e.message}` });
            }
        }
    }
    return { adapter: [vendor, architecture, description].join(' '), features: [...adapter.features], refused };
}

(async () => {
    const shaders = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
    const which = process.argv[3] ? { executablePath: process.argv[3] } : { channel: 'msedge' };
    const software = process.env.HORIZON_ADAPTER === 'card' ? [] : ['--use-webgpu-adapter=swiftshader'];
    const browser = await chromium.launch({ ...which, headless: true, args: ['--enable-unsafe-webgpu', ...software] });
    try {
        const page = await browser.newPage();
        // Only a page from localhost gets WebGPU without a certificate. Nothing is served, this answers for it.
        await page.route('**/*', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }));
        await page.goto('http://localhost/');
        const found = await page.evaluate(check, shaders);
        if (found.error) throw Error(found.error);
        console.log(`${browser.version()} on ${found.adapter}: ${shaders.length} shaders, ${found.refused.length} faults`);
        console.log(`features: ${found.features.join(', ')}`);
        for (const f of found.refused) console.log(`\n${f.name}${f.entry ? ` ${f.entry}` : ` line ${f.line}`}: ${f.message}\n    ${f.code ?? ''}`);
        process.exitCode = found.refused.length ? 1 : 0;
    } finally {
        await browser.close();
    }
})().catch(error => { console.error(error); process.exitCode = 2; });
