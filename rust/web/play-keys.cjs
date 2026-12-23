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
    let task = '';
    let lines = 0;
    let beats = 0;
    // One message of the console has everything a tick printed.
    const { browser, page } = await open({ width: 640, height: 360 }, fail, text => text.split('\n').forEach(said));
    function said(text) {
        const line = /^tick \d+ (x .*)$/.exec(text);
        if (text.startsWith('task ')) task = text;
        if (text.startsWith('at ')) beats += 1;
        if (line) {
            heard = line[1];
            lines += 1;
            console.log(`  ${text}`);
        }
    }
    const hears = async (what, when) => {
        for (const until = Date.now() + 30_000; heard !== what && Date.now() < until;) await page.waitForTimeout(20);
        if (heard === what) console.log(`ok: ${when}`);
        else fail(`${when}: the game hears "${heard}" and not "${what}"`);
    };
    // Between two of its signs the game has at least twenty ticks, so it would have heard a key that is held.
    const ticksPass = async () => {
        const enough = beats + 2;
        for (const until = Date.now() + 30_000; beats < enough && Date.now() < until;) await page.waitForTimeout(20);
        if (beats < enough) fail('the game stands still');
    };
    const nothing = 'x 0 y 0 jump false';
    try {
        await begin(page, server.address, fail);
        await hears(nothing, 'the game runs');
        for (const until = Date.now() + 10_000; !task && Date.now() < until;) await page.waitForTimeout(20);
        if (task === 'task 42') console.log('ok: a thread func gives its result');
        else fail(`the thread func gave "${task}"`);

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

        // What is typed into a field of the page belongs to the field.
        for (const [kind, has] of [['input', 'ad ad'], ['textarea', 'ad ad'], ['div', 'ad ad'], ['select', 'apple']]) {
            await page.evaluate(kind => {
                const field = document.createElement(kind);
                field.id = 'field';
                field.style.cssText = 'position: fixed; top: 60px; left: 0; width: 160px; height: 40px;';
                if (kind === 'div') field.contentEditable = 'true';
                if (kind === 'select') field.innerHTML = '<option>none</option><option>apple</option>';
                document.body.append(field);
            }, kind);
            if (kind === 'select') await page.focus('#field');
            else await page.mouse.click(80, 80);
            const before = lines;
            // The space bar would open the list of a select.
            for (const key of kind === 'select' ? ['KeyA'] : ['KeyA', 'KeyD', 'Space']) {
                await page.keyboard.down(key);
                if (key !== 'Space') await ticksPass();
                await page.keyboard.up(key);
            }
            if (kind !== 'select') for (const key of ['KeyA', 'KeyX', 'ArrowLeft', 'KeyD', 'Delete']) await page.keyboard.press(key);
            const [text, still] = await page.evaluate(() => {
                const field = document.getElementById('field');
                return [field.value ?? field.innerText.replaceAll('\u00a0', ' '), document.activeElement === field];
            });
            if (text !== has) fail(`the ${kind} has "${text}" and not "${has}"`);
            else if (!still) fail(`the ${kind} lost the focus`);
            else if (lines !== before) fail(`the game heard what was typed into the ${kind}`);
            else console.log(`ok: the ${kind} keeps its keys`);
            await page.mouse.click(400, 250);
            await page.keyboard.down('KeyD');
            await hears('x 1 y 0 jump false', 'the game again after a click on it');
            await page.keyboard.up('KeyD');
            await hears(nothing, 'the key let go');
            await page.evaluate(() => document.getElementById('field').remove());
        }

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

        // A game that can't go on tells the player, and doesn't just stand there.
        const broken = { ...files, 'scenes/Main.scene.hor': 'scene 2d\nentity Odd {\n    NobodyKnowsThis odd {},\n}\n' };
        const second = await serve(folder, fail, { '/index.html': html, '/game.hpak': pack(broken) });
        const other = await browser.newPage();
        await other.goto(second.address);
        await other.waitForFunction(() => document.documentElement.dataset.game === 'failed', null, { timeout: 30_000 }).catch(() => {});
        const says = await other.locator('#message').innerText();
        if (says.includes('The game had to stop.') && says.includes('NobodyKnowsThis')) console.log('ok: a game that stops says why');
        else fail(`a game that stops says "${says}"`);
        second.close();
        await other.close();

        // One that ends by itself has a page for it, with a way to begin again.
        await page.evaluate(async () => (await import('/horizon-page.js')).leave());
        await page.waitForFunction(() => document.documentElement.dataset.game === 'ended', null, { timeout: 30_000 }).catch(() => {});
        const last = await page.locator('#message').innerText();
        if (!last.includes('The game is over.')) fail(`a game that has ended says "${last}"`);
        heard = '';
        await page.locator('#again').click({ timeout: 5_000 });
        await hears(nothing, 'the game begins again after its end');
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
