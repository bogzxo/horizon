// Opens a game that Hex published for the browser, holds keys in it and saves a picture after each.
//
//   node play-game.cjs <folder of the game, or an address> <where the pictures go, without .png> [keys, as "KeyW:2000 Space:300"]
//
// With a folder it serves the game itself, with an address it plays from that server. Needs playwright-core and takes Edge,
// with a profile of its own that is gone afterwards. It draws with a software adapter unless HORIZON_ADAPTER=card. The
// software adapter needs seconds for a frame of a 3D game, so the page is small there and keys have to be held for longer.
// `play-keys.cjs` checks the keys themselves, by ticks.
// Anything the page calls an error, a file that is missing and a key that changes nothing in the picture make it fail.
// Something that moves by itself changes the picture as well, so look at the pictures too.
const { serve, open, begin, state, sound, late } = require('./published.cjs');

const [where, pictures, keys = ''] = process.argv.slice(2);
if (!where || !pictures) {
    console.error('node play-game.cjs <folder or address> <where the pictures go> [keys]');
    process.exit(2);
}
const errors = [];
const fail = error => {
    errors.push(error);
    console.log(`error: ${error}`);
};

(async () => {
    const server = /^https?:/.test(where) ? { address: where, close() {} } : await serve(where, fail);
    const [width, height] = process.env.HORIZON_ADAPTER === 'card' ? [960, 540] : [320, 180];
    const { browser, page } = await open({ width, height }, fail);
    try {
        await begin(page, server.address, fail);
        await page.waitForTimeout(Number(process.env.SETTLE ?? 5000));
        let before = await page.screenshot({ path: `${pictures}_0.png` });
        for (const [index, held] of keys.split(' ').filter(Boolean).entries()) {
            const [key, time] = held.split(':');
            await page.keyboard.down(key);
            await page.waitForTimeout(Number(time));
            const after = await page.screenshot({ path: `${pictures}_${index + 1}.png` });
            await page.keyboard.up(key);
            if (after.equals(before)) fail(`${key} changed nothing in the picture`);
            before = after;
        }
        const frames = await page.evaluate(() => new Promise(done => {
            let count = 0;
            const began = performance.now();
            const frame = () => {
                count += 1;
                const passed = performance.now() - began;
                passed > 4000 ? done(count * 1000 / passed) : requestAnimationFrame(frame);
            };
            requestAnimationFrame(frame);
        }));
        if (await state(page) !== 'running') fail('the game has stopped');
        const pipelines = await late(page);
        if (pipelines.length) fail(`${pipelines.length} pipelines stopped the page for being compiled: ${pipelines.join(', ')}`);
        const outputs = await sound(page);
        if (keys && outputs.some(output => output !== 'running')) fail(`after a key the sound is ${outputs}`);
        console.log(`${errors.length} errors, sound ${outputs.join(' ') || 'none'}, ${frames.toFixed(1)} frames a second, Edge or Chromium ${browser.version()}`);
    } finally {
        await browser.close();
        server.close();
    }
    process.exitCode = errors.length ? 1 : 0;
})().catch(error => {
    console.error(error);
    process.exit(2);
});
