// Checks in a browser that the keys reach a published game, with the little game in `key-game`, which prints what it hears.
//
//   node play-keys.cjs <folder that `build.ps1 horizon-page -Release` made>
//
// Needs playwright-core and Edge. It needs no Hex, because it packs the game itself, and it looks at ticks and not at
// pictures, so a slow adapter makes it slower and not wrong.
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { serve, open, begin, sound } = require('./published.cjs');

const [folder] = process.argv.slice(2);
if (!folder) {
    console.error('node play-keys.cjs <folder of the page>');
    process.exit(2);
}

/// The files as `game.hpak`. A pack without compiled scripts has them compiled by the page.
function pack(files) {
    const entries = Object.entries(files).sort(([a], [b]) => (a < b ? -1 : 1)).map(([name, text]) => [Buffer.from(name), Buffer.from(text)]);
    const head = Buffer.alloc(12);
    head.write('HZPAK001');
    head.writeUInt32LE(entries.length, 8);
    let offset = entries.reduce((sum, [name]) => sum + 50 + name.length, 12);
    const index = entries.map(([name, bytes]) => {
        const row = Buffer.alloc(18);
        row.writeUInt16LE(name.length, 0);
        row.writeBigUInt64LE(BigInt(offset), 2);
        row.writeBigUInt64LE(BigInt(bytes.length), 10);
        offset += bytes.length;
        return Buffer.concat([row, createHash('sha256').update(bytes).digest(), name]);
    });
    return Buffer.concat([head, ...index, ...entries.map(([, bytes]) => bytes)]);
}

const errors = [];
const fail = error => {
    errors.push(error);
    console.log(`error: ${error}`);
};

(async () => {
    const game = path.join(__dirname, 'key-game');
    const files = { '__hpak__/manifest.json': JSON.stringify({ format: 'HZPAK001', name: 'Keys', entry_scene: 'scenes/Main.scene.hor' }) };
    for (const file of ['project.hor', 'scenes/Main.scene.hor', 'scripts/Listener.hor']) files[file] = fs.readFileSync(path.join(game, file), 'utf8');
    const html = fs.readFileSync(path.join(folder, 'game.html'));
    const server = await serve(folder, fail, { '/index.html': html, '/game.hpak': pack(files) });

    // What the game said last, with its tick, and who waits for something of it.
    let heard = '';
    const { browser, page } = await open({ width: 640, height: 360 }, fail, text => {
        const line = /^tick (\d+) (x .*)$/.exec(text.trim());
        if (line) {
            heard = line[2];
            console.log(`  ${text.trim()}`);
        }
    });
    const hears = async (what, when) => {
        for (const until = Date.now() + 30_000; heard !== what && Date.now() < until;) await page.waitForTimeout(20);
        if (heard === what) console.log(`ok: ${when}`);
        else fail(`${when}: the game hears "${heard}" and not "${what}"`);
    };
    const nothing = 'x 0 y 0 jump false';
    try {
        await begin(page, server.address, fail);
        await hears(nothing, 'the game runs');

        await page.keyboard.down('KeyD');
        await hears('x 1 y 0 jump false', 'a key right after loading, without a click');
        await page.keyboard.up('KeyD');
        await hears(nothing, 'the key let go');
        const outputs = await sound(page);
        if (!outputs.length || outputs.some(output => output !== 'running')) fail(`after the first key the sound is "${outputs}"`);
        else console.log('ok: sound may play after the first key');

        // Something else on the page has the focus.
        await page.evaluate(() => {
            const other = document.createElement('button');
            other.id = 'other';
            other.style.cssText = 'position: fixed; top: 0; left: 0; width: 80px; height: 40px;';
            document.body.append(other);
            other.focus();
        });
        await page.keyboard.down('KeyA');
        await hears('x -1 y 0 jump false', 'a key while a button has the focus');
        await page.keyboard.up('KeyA');
        await hears(nothing, 'that key let go');
        await page.mouse.click(20, 20);
        if (await page.evaluate(() => document.activeElement?.id) !== 'horizon-canvas') fail('a click beside the canvas keeps the focus');

        // Browsers scroll with these.
        await page.evaluate(() => {
            document.documentElement.style.overflow = document.body.style.overflow = 'visible';
            document.body.style.height = '4000px';
        });
        await page.keyboard.down('Space');
        await hears('x 0 y 0 jump true', 'the space bar');
        await page.keyboard.up('Space');
        await hears(nothing, 'the space bar let go');
        for (const key of ['ArrowDown', 'PageDown', 'End']) await page.keyboard.press(key);
        await page.waitForTimeout(500);
        const scrolled = await page.evaluate(() => scrollY + document.body.scrollTop);
        if (scrolled) fail(`the keys scrolled the page by ${scrolled}`);
        else console.log('ok: the page stays where it is');
        await page.evaluate(() => document.body.style.height = '100%');

        // A key that is held while the page loses the focus would go on for ever, because nobody hears it let go.
        await hears(nothing, 'the arrow let go');
        await page.keyboard.down('KeyD');
        await hears('x 1 y 0 jump false', 'a key held');
        await page.evaluate(() => document.activeElement.blur());
        await hears(nothing, 'the page without the focus, and the key still held');
        await page.keyboard.up('KeyD');

        // The picture is the whole window, also when that changes.
        for (const [width, height] of [[640, 360], [900, 500], [320, 180]]) {
            await page.setViewportSize({ width, height });
            const fits = () => page.evaluate(([width, height]) => {
                const all = [...document.querySelectorAll('canvas')], { x, y, width: w, height: h } = all[0].getBoundingClientRect();
                const is = JSON.stringify([all.length, x, y, w, h, all[0].width, all[0].height]);
                return is === JSON.stringify([1, 0, 0, width, height, width, height]) ? '' : is;
            }, [width, height]);
            for (const until = Date.now() + 15_000; await fits() && Date.now() < until;) await page.waitForTimeout(50);
            const wrong = await fits();
            if (wrong) fail(`in a window of ${width}x${height} the canvases, place and size are ${wrong}`);
            else console.log(`ok: the picture fills ${width}x${height}`);
        }
    } finally {
        await browser.close();
        server.close();
    }
    console.log(`${errors.length} errors`);
    process.exitCode = errors.length ? 1 : 0;
})().catch(error => {
    console.error(error);
    process.exit(2);
});
