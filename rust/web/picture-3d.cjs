// Opens the example web3d in a headless browser, waits until its picture has settled and saves it.
//
//   node picture-3d.cjs <folder that build.ps1 made> <picture.png> [parts of the scene, or a scene of the project in its folder `game`] [program of another browser]
//
// Needs playwright-core and takes Edge, with a profile of its own that is gone afterwards. It draws with a software
// adapter, at half the size each way, unless HORIZON_ADAPTER=card. Anything the page calls an error makes it fail.
const { chromium } = require('playwright-core');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');

const [folder, picture, parts, program] = process.argv.slice(2);
const root = path.resolve(folder);
const types = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };

/// What the page has fetched, and how much of that in parts of files.
const asked = { requests: 0, parts: 0, bytes: 0 };
/// With HORIZON_DAMAGE the first answer for each part of a mesh, a texture or finished light has a wrong bit. These have been sent.
const damaged = new Set();
const server = http.createServer((request, response) => {
    const file = path.join(root, decodeURIComponent(new URL(request.url, 'http://localhost').pathname));
    if (!file.startsWith(root + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) {
        response.writeHead(404).end();
        return;
    }
    const type = { 'Content-Type': types[path.extname(file)] ?? 'application/octet-stream', 'Accept-Ranges': 'bytes' };
    const { size, mtime } = fs.statSync(file);
    // As most servers do it. The browser may keep every answer then.
    Object.assign(type, { ETag: `"${size}-${mtime.getTime()}"`, 'Last-Modified': 'Mon, 01 Dec 2025 10:00:00 GMT' });
    const range = /^bytes=(\d+)-(\d+)$/.exec(request.headers.range ?? '');
    asked.requests += 1;
    if (!range) {
        asked.bytes += size;
        response.writeHead(200, type);
        fs.createReadStream(file).pipe(response);
        return;
    }
    const [start, end] = [Number(range[1]), Math.min(Number(range[2]), size - 1)];
    if (start > end) {
        response.writeHead(416, { 'Content-Range': `bytes */${size}` }).end();
        return;
    }
    asked.parts += 1;
    asked.bytes += end + 1 - start;
    response.writeHead(206, { ...type, 'Content-Range': `bytes ${start}-${end}/${size}`, 'Content-Length': end + 1 - start });
    const part = `${file} ${start}`;
    if (process.env.HORIZON_DAMAGE && /\.(hmesh|hlight|bc7|bc5|bc6h|bc4)$/.test(file) && !damaged.has(part)) {
        damaged.add(part);
        const bytes = Buffer.alloc(end + 1 - start);
        const open = fs.openSync(file);
        fs.readSync(open, bytes, 0, bytes.length, start);
        fs.closeSync(open);
        bytes[bytes.length >> 1] ^= 1;
        response.end(bytes);
        return;
    }
    fs.createReadStream(file, { start, end }).pipe(response);
});

(async () => {
    await new Promise(done => server.listen(0, '127.0.0.1', done));
    const card = process.env.HORIZON_ADAPTER === 'card';
    const which = program ? { executablePath: program } : { channel: 'msedge' };
    const args = card ? [] : ['--enable-unsafe-webgpu', '--use-webgpu-adapter=swiftshader'];
    const browser = await chromium.launch({ ...which, headless: true, args });
    const errors = [];
    const fail = error => {
        errors.push(error);
        console.log(`error: ${error}`);
    };
    try {
        const page = await browser.newPage({ viewport: card ? { width: 1280, height: 720 } : { width: 640, height: 360 } });
        page.on('console', message => {
            // Browsers on Windows say of every page that they choose the card themselves.
            const known = message.text().includes('crbug.com/369219127')
                // A damaged page of a mesh is told of and asked for again.
                || process.env.HORIZON_DAMAGE && message.text().includes('cannot be read for now');
            if (!known && ['error', 'warning'].includes(message.type())) fail(message.text());
            else console.log(message.text());
        });
        page.on('pageerror', error => fail(String(error.stack ?? error)));
        await page.goto(`http://127.0.0.1:${server.address().port}/index.html?example=web3d&check=still&scene=${parts ?? ''}`);
        const settled = page.waitForFunction(() => document.getElementById('horizon-canvas')?.dataset.settled, null, { timeout: 200_000 })
            .catch(error => fail(error.message));
        // What goes wrong is said at once, not after the long wait.
        while (!errors.length && !(await Promise.race([settled.then(() => true), new Promise(next => setTimeout(next, 500, false))])));
        const said = await page.evaluate(() => ({ ...document.getElementById('horizon-canvas')?.dataset }));
        console.log(browser.version(), said, asked, `${damaged.size} damaged`);
        await page.screenshot({ path: picture });
    } finally {
        await browser.close();
        server.close();
    }
    process.exitCode = errors.length ? 1 : 0;
})().catch(error => { console.error(error); process.exit(2); });
