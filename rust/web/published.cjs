// What the checks of published games share: a web server for one folder, and a browser with a page that keeps its errors.
const { chromium } = require('playwright-core');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');

const types = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };

/// Serves `folder`, and `more` (a path with its bytes) as if it lay there as well. Answers requests for parts of files.
async function serve(folder, fail, more = {}) {
    const root = path.resolve(folder);
    const read = pathname => {
        if (more[pathname]) return more[pathname];
        const file = path.join(root, decodeURIComponent(pathname));
        const inside = file.startsWith(root + path.sep) && fs.existsSync(file) && fs.statSync(file).isFile();
        return inside ? fs.readFileSync(file) : null;
    };
    const server = http.createServer((request, response) => {
        const { pathname } = new URL(request.url, 'http://localhost');
        const bytes = read(pathname === '/' ? '/index.html' : pathname);
        if (!bytes) {
            fail(`missing ${pathname}`);
            response.writeHead(404).end();
            return;
        }
        const type = { 'Content-Type': types[path.extname(pathname)] ?? (pathname === '/' ? 'text/html' : 'application/octet-stream'), 'Accept-Ranges': 'bytes' };
        const range = /^bytes=(\d+)-(\d*)$/.exec(request.headers.range ?? '');
        if (!range) {
            response.writeHead(200, { ...type, 'Content-Length': bytes.length }).end(bytes);
            return;
        }
        const start = Number(range[1]);
        const end = Math.min(range[2] ? Number(range[2]) : bytes.length - 1, bytes.length - 1);
        if (start > end) {
            response.writeHead(416, { 'Content-Range': `bytes */${bytes.length}` }).end();
            return;
        }
        response.writeHead(206, { ...type, 'Content-Range': `bytes ${start}-${end}/${bytes.length}`, 'Content-Length': end + 1 - start });
        response.end(bytes.subarray(start, end + 1));
    });
    await new Promise(done => server.listen(0, '127.0.0.1', done));
    return { address: `http://127.0.0.1:${server.address().port}/`, close: () => server.close() };
}

/// Edge without a window and with a profile of its own that is gone afterwards. It draws with a software adapter unless
/// HORIZON_ADAPTER=card. HORIZON_BROWSER_CHANNEL names another browser that playwright-core finds.
///
/// Closing it ends all of its processes at once, because the one that draws can be left over when the browser goes first.
/// A check that isn't done after HORIZON_LIMIT seconds, 180 without it, fails and closes its browser too. Whoever runs
/// it with a limit from outside gives it more than that.
async function open(viewport, fail, said = () => {}) {
    const args = ['--mute-audio'];
    if (process.env.HORIZON_ADAPTER !== 'card') args.push('--enable-unsafe-webgpu', '--use-webgpu-adapter=swiftshader');
    const started = await chromium.launchServer({ channel: process.env.HORIZON_BROWSER_CHANNEL ?? 'msedge', headless: true, args });
    const seconds = Number(process.env.HORIZON_LIMIT ?? 180);
    const late = setTimeout(async () => {
        console.error(`error: not done after ${seconds} seconds`);
        await started.kill();
        process.exit(3);
    }, seconds * 1000);
    const browser = await chromium.connect(started.wsEndpoint()).catch(async error => {
        clearTimeout(late);
        await started.kill();
        throw error;
    });
    browser.close = async () => {
        clearTimeout(late);
        await started.kill();
    };
    const page = await browser.newPage({ viewport });
    page.setDefaultTimeout(90_000);
    await page.addInitScript(() => {
        window.soundOutputs = [];
        window.AudioContext = class extends AudioContext {
            constructor(...from) {
                super(...from);
                window.soundOutputs.push(this);
            }
        };
        // The renderer of 3D scenes orders its pipelines ahead. One that it makes without having ordered it lets the
        // page stand still while it is compiled. Those for 2D are small and aren't ordered, and their names begin with
        // Horizon.
        const ordered = new Set();
        window.latePipelines = [];
        const name = ({ label, layout, compute, vertex, fragment }) => {
            const stages = [compute, vertex, fragment].map(stage => stage && [stage.entryPoint, stage.constants, stage.module.label]);
            return JSON.stringify([label, layout.label, stages]);
        };
        const device = window.GPUDevice?.prototype;
        for (const kind of device ? ['Compute', 'Render'] : []) {
            const [make, order] = [device[`create${kind}Pipeline`], device[`create${kind}PipelineAsync`]];
            device[`create${kind}Pipeline`] = function (descriptor) {
                const is3D = !/^horizon/i.test(descriptor.label);
                if (is3D && ordered.size > 0 && !ordered.has(name(descriptor))) window.latePipelines.push(descriptor.label);
                return make.call(this, descriptor);
            };
            device[`create${kind}PipelineAsync`] = function (descriptor) {
                ordered.add(name(descriptor));
                return order.call(this, descriptor);
            };
        }
    });
    page.on('console', message => {
        // Browsers on Windows say of every page that they choose the card themselves.
        const known = message.text().includes('crbug.com/369219127');
        if (!known && ['error', 'warning'].includes(message.type())) fail(message.text().slice(0, 600));
        else said(message.text());
    });
    page.on('pageerror', error => fail(String(error.stack ?? error).slice(0, 1500)));
    return { browser, page };
}

/// Waits until the game runs, and says what the page says if it doesn't.
async function begin(page, address, fail) {
    await page.goto(address);
    await page.waitForFunction(() => document.documentElement.dataset.game !== 'loading');
    if (await state(page) !== 'running') fail(`the page says ${await page.locator('#message').innerText()}`);
}

const state = page => page.evaluate(() => document.documentElement.dataset.game);

/// What the outputs for sound do, "running" or "suspended" each. A browser lets them run after a key or a click.
const sound = page => page.evaluate(() => window.soundOutputs.map(output => output.state));

/// The pipelines of the 3D renderer that were first compiled while the game ran.
const late = page => page.evaluate(() => window.latePipelines);

module.exports = { serve, open, begin, state, sound, late };
