// Optional runtime verification. Use a loopback server rooted at target/web.
// Node with playwright-core, and a locally installed Edge or Chromium channel.
const { chromium } = require('playwright-core');
const fs = require('node:fs');
const path = require('node:path');
const {createHash} = require('node:crypto');
const local = process.argv[2] === '--local';
const base = new URL(local ? 'http://127.0.0.1/' : process.argv[2]);
if (base.protocol !== 'http:' || !['localhost', '127.0.0.1'].includes(base.hostname))
    throw Error('Expected loopback HTTP origin');
const out = path.resolve(process.argv[3]);
fs.mkdirSync(out, { recursive: true });
const matrix = fs.readFileSync(path.join(__dirname, 'examples.csv'), 'utf8')
    .trim().split(/\r?\n/).slice(1).map(line => line.split(',')[0]);
const selected = process.argv.slice(4);
const checkTabs = process.env.HORIZON_CHECK_TABS === '1';
const routes = selected.length ? selected : [...matrix, 'terminal', 'render-scale', 'checks'];
const save = (key, data) => fs.writeFileSync(path.join(out, key + '.json'), JSON.stringify(data, null, 2));
const seed = '24301';
const expectedChecks = new Set([
    'check-crt-resolution', 'check-render-scale-quality', 'check-render-scale',
    'check-ui-parts', 'check-ui-apple', 'check-surface', 'check-tilemap', 'check-physics',
    'check-particles', 'check-render-pipeline-2d', 'check-ui-text', 'check-ui-skins',
    'check-ui', 'check-ui-layout', 'check-ui-controls', 'check-ui-navigation',
]);

// Only expose the ten generated packages, never the Cargo target or its evidence.
async function servePackages() {
    const root = fs.realpathSync(path.join(process.env.CARGO_TARGET_DIR, 'web'));
    const files = new Map();
    const hashes = {};
    const types = {'.html':'text/html', '.wasm':'application/wasm', '.js':'text/javascript',
        '.txt':'text/plain', '.hor':'text/plain', '.json':'application/json'};
    function include(key) {
        const file = path.join(root, key);
        const stat = fs.lstatSync(file);
        if (stat.isDirectory()) {
            for (const child of fs.readdirSync(file)) include(key+'/'+child);
        } else if (stat.isFile()) {
            files.set('/'+key,file);
            hashes[key]=createHash('sha256').update(fs.readFileSync(file)).digest('hex');
        } else throw Error('Unsupported package entry '+key);
    }
    include('index.html');
    const required = new Set(routes.map(exampleFor));
    for (const name of matrix.filter(n=>required.has(n))) {
        include(name);
        for (const ext of ['.js','_bg.wasm'])
            if (!hashes[name+'/'+name+ext]) throw Error('Missing package '+name+ext);
    }
    hashes.diagnostics=createHash('sha256').update(fs.readFileSync(require.resolve('./browser-diagnostics.cjs'))).digest('hex');
    hashes.harness=createHash('sha256').update(fs.readFileSync(__filename)).digest('hex');
    save('packages',hashes);
    const server = require('node:http').createServer((req,res) => {
        const key = req.url.split('?')[0];
        const file = files.get(key==='/' ? '/index.html' : key);
        if (!file || req.method!=='GET') { res.writeHead(404).end(); return; }
        const bytes=fs.readFileSync(file);
        const hash=createHash('sha256').update(bytes).digest('hex');
        if (hash!==hashes[path.relative(root,file).split(path.sep).join('/')]) {
            res.writeHead(409).end(); return;
        }
        res.writeHead(200,{'Content-Type':types[path.extname(file)]||'application/octet-stream',
            'Cache-Control':'no-store','Content-Length':bytes.byteLength});
        res.end(bytes);
    });
    await new Promise((resolve,reject)=>server.once('error',reject).listen(0,'127.0.0.1',resolve));
    base.port=String(server.address().port);
    process.env.HORIZON_WEB_MANIFEST=path.join(out,'packages.json');
    return server;
}

async function checkTerminal(page, result, out) {
    const pane = page.locator('#horizon-canvas');
    const screen = async () => (await pane.getAttribute('data-terminal-screen')) || '';
    await page.waitForFunction(() => document.querySelector('canvas').dataset.terminalScreen?.trim());
    const clip = { x:22, y:117, width:680, height:210 };
    const snap = name => page.screenshot({ clip, path:path.join(out, 'terminal-'+name+'.png') });
    const start = await snap('start');
    await page.mouse.click(140,165);
    const submit = async (source, expected) => {
        await page.keyboard.type(source, {delay:35});
        await page.keyboard.press('Enter');
        await page.waitForFunction(text => document.querySelector('canvas').dataset.terminalScreen
            ?.split('\n').some(line=>line.trim()===text), expected);
    };
    await page.keyboard.type('let a = 20', {delay:35});
    await page.keyboard.press('Enter');
    await page.waitForFunction(() => document.querySelector('canvas').dataset.terminalScreen?.includes('let a = 20'));
    await submit('a + 1','21');
    const first = await snap('value');
    await submit('a + 3','23');
    const second = await snap('retained');
    result.repl = await screen();
    if (start.equals(first) || first.equals(second)) throw Error('Terminal command output did not repaint');
}

async function checkScaleSteps(page, result, out) {
    const steps = result.steps = [];
    await page.keyboard.press('p'); // freeze the automatic camera pan
    const inspect = async (scale, width, height) => {
        await page.waitForFunction(([scale,size]) => {
            const c=document.querySelector('canvas');
            return c.dataset.scaleCaption?.endsWith('F4 scale '+scale) &&
                window.horizonEvidence.sizes.at(-1)===size;
        }, [scale,width+'x'+height]);
        const frames=await page.evaluate(()=>window.horizonEvidence.frames);
        await page.waitForFunction(n=>window.horizonEvidence.frames>n, frames);
        const tag='scale-step-'+steps.length;
        const shot=await page.screenshot({path:path.join(out,tag+'.png')});
        const edges=await page.evaluate(async data=>{
            const image=await createImageBitmap(new Blob([Uint8Array.from(atob(data), c=>c.charCodeAt(0))],{type:'image/png'}));
            const w=image.width,h=image.height;
            const ctx=new OffscreenCanvas(w,h).getContext('2d');
            ctx.drawImage(image,0,0);
            image.close();
            const p=ctx.getImageData(0,0,w,h).data;
            let edges=0;
            for (let y=145;y<h-60;y+=3) for(let x=45;x<w-50;x+=3) {
                const i=4*(y*w+x);
                if(Math.abs(p[i+12]-p[i])+Math.abs(p[i+13]-p[i+1])+Math.abs(p[i+14]-p[i+2])>15) edges++;
            }
            return edges;
        },shot.toString('base64'));
        steps.push({scale,width,height,edges});
        if (edges<100) throw Error('World missing at '+tag);
    };
    await inspect('auto',1280,800);
    for (const size of [[1280,800],[960,640],[761,521],[1280,800]]) {
        await page.setViewportSize({width:size[0],height:size[1]});
        await page.waitForFunction(s=>window.horizonEvidence.sizes.at(-1)===s,size.join('x'));
        for (const scale of ['native','75%','50%','auto']) {
            await page.keyboard.press('F4');
            await inspect(scale,...size);
        }
    }
}

async function checkLanguages(page, result, out) {
    const canvas = page.locator('#horizon-canvas');
    async function expectLanguage(lang, word) {
        await page.waitForFunction(([lang, word]) => {
            const c=document.getElementById('horizon-canvas');
            return c.lang===lang && c.getAttribute('aria-description')?.includes(word) &&
                window.horizonEvidence.frames>0;
        }, [lang,word]);
        await page.waitForTimeout(250);
        const title = await canvas.getAttribute('aria-label');
        if (!title?.includes(lang==='fr' ? 'Toile' : 'Canvas')) throw Error('Unexpected translated title '+title);
        return title;
    }
    async function preserveEvidence() {
        const obs=await page.evaluate(() => window.horizonEvidence);
        if (!obs.adapter || obs.adapter[2] || obs.errors.length) throw Error('WebGPU error before reload: '+JSON.stringify(obs.errors));
        result.languagePages.push(obs);
    }
    result.languagePages=[];
    await expectLanguage('en','steer');
    const pref='horizon:config/HorizonCanvas/language';
    if (await page.evaluate(k=>localStorage.getItem(k)!==null,pref))
        throw Error('Canvas did not start with a fresh language preference');
    const brush = async expected => page.waitForFunction(value =>
        document.querySelector('#horizon-canvas').dataset.brushPreset===value,expected);
    await brush('1.35');
    result.firstVisit=await canvas.getAttribute('data-brush-preset');
    const clip = {x:36,y:34,width:255,height:24};
    const before=await page.screenshot({clip,path:path.join(out,'canvas-title-en.png')});
    await page.keyboard.press('l');
    await expectLanguage('fr','diriger');
    const after=await page.screenshot({clip,path:path.join(out,'canvas-title-fr.png')});
    if (before.equals(after)) throw Error('Rendered canvas title did not change');
    await page.screenshot({path:path.join(out,'canvas-fr.png')});
    result.languageStorage=await canvas.getAttribute('data-language-storage');
    if (result.languageStorage!=='persistent') throw Error('Persistent storage unavailable in fresh Edge profile');
    if (!(await page.evaluate(k=>atob(localStorage.getItem(k)||'')==='fr',pref)))
        throw Error('French preference not written');
    if (await canvas.getAttribute('data-language-error')) throw Error('Language pack did not load');
    for (const name of ['manifest.txt','lang/en/parts/controls.hor','lang/fr/parts/controls.hor']) {
        if (!result.resources.some(([file,status])=>file.endsWith('/canvas/'+name) && status===200))
            throw Error('Missing canvas asset '+name);
    }
    await preserveEvidence();
    await page.reload({waitUntil:'domcontentloaded'});
    if (result.languageStorage==='persistent') {
        await expectLanguage('fr','diriger');
        await page.keyboard.press('l');
    }
    await expectLanguage('en','steer');
    await preserveEvidence();
    // Omit one entry in the delivered manifest. Resolve the real HIDL file
    // against the resulting partial cache and retain the working language.
    const manifest='**/canvas/manifest.txt';
    await page.route(manifest, async route => {
        const response=await route.fetch();
        const body=(await response.text()).split(/\r?\n/).filter(p=>p!=='canvas/lang/fr/parts/controls.hor').join('\n');
        await route.fulfill({response,body});
    });
    await page.reload({waitUntil:'domcontentloaded'});
    await expectLanguage('en','steer');
    await page.keyboard.press('l');
    await page.waitForFunction(()=>document.getElementById('horizon-canvas').dataset.languageError);
    result.missingLanguage=await canvas.getAttribute('data-language-error');
    await expectLanguage('en','steer');
    const missing=await page.screenshot({path:path.join(out,'canvas-missing.png')});
    // Check the actual light-blue HUD glyphs in the diagnostic row. Long
    // HIDL include chains used to fill this row up to the right edge.
    result.notice=await page.evaluate(async data=>{
        const bytes=Uint8Array.from(atob(data),c=>c.charCodeAt(0));
        const image=await createImageBitmap(new Blob([bytes],{type:'image/png'}));
        const ctx=new OffscreenCanvas(image.width,22).getContext('2d');
        ctx.drawImage(image,0,98-image.height);
        image.close();
        const {data:p,width:w}=ctx.getImageData(0,0,ctx.canvas.width,22);
        let left=0,right=0;
        for (let i=0;i<p.length;i+=4) {
            if (p[i]>=135 && p[i+1]>=150 && p[i+2]>=175 && p[i+2]>p[i]) {
                if ((i/4)%w<440) left++; else right++;
            }
        }
        return {left,right};
    },missing.toString('base64'));
    if (result.notice.left<100 || result.notice.right>result.notice.left/2)
        throw Error('Missing or overflowing language error text');
    await preserveEvidence();
    await page.unroute(manifest);
    await page.reload({waitUntil:'domcontentloaded'});
    await expectLanguage('en','steer');
    if (await canvas.getAttribute('data-language-error')) throw Error('Language pack did not recover');
    await brush('1.35');
}

async function checkVisibility(page, result) {
    const session = await page.context().newCDPSession(page);
    // Let the browser manage focus and visibility during a real tab switch.
    await session.send('Emulation.setFocusEmulationEnabled', {enabled:false});
    const read = () => page.evaluate(() => ({
        state:document.visibilityState, reported:document.documentElement.dataset.visibility,
        frames:window.horizonEvidence.frames
    }));
    const history = result.tabVisibility = [await read()];
    const first=await session.send('Browser.getWindowForTarget');
    const other=await page.context().newPage();
    try {
        const second=await page.context().newCDPSession(other);
        const next=await second.send('Browser.getWindowForTarget');
        result.sameWindow=first.windowId===next.windowId;
        await other.bringToFront();
        // A background document may suspend its own timers. Poll from Node.
        for (let i=0;i<20;i++) {
            await new Promise(resolve => setTimeout(resolve,150));
            const snapshot=await read();
            if (snapshot.state==='hidden' && snapshot.reported==='hidden') {
                history.push(snapshot);
                break;
            }
        }
        if (history.length!==2) throw Error('Second tab did not hide the canvas');
    } finally {
        await page.bringToFront();
        await other.close();
        await session.detach();
    }
    await page.waitForFunction(count => document.visibilityState==='visible' &&
        document.documentElement.dataset.visibility==='visible' && window.horizonEvidence.frames>count,
        history[1].frames);
    history.push(await read());
    const events=await page.evaluate(()=>window.horizonEvidence.visibilityEvents);
    if (!result.sameWindow || events.filter(e=>e.trusted).slice(-2).map(e=>e.state).join(',')!=='hidden,visible')
        throw Error('Missing same-window visibility transitions');
}

async function checkThreeBody(page, result, out) {
    const canvas=page.locator('#horizon-canvas');
    const states=result.scenarios=[];
    const key=async (key, expected) => {
        await page.keyboard.press(key);
        await page.waitForFunction(text=>document.getElementById('horizon-canvas').getAttribute('aria-label')?.includes(text),expected);
        await page.waitForTimeout(180);
        states.push(await canvas.getAttribute('aria-label'));
    };
    const snap=name=>page.screenshot({path:path.join(out,'three-'+name+'.png')});
    const prefix='horizon:data/ThreeBody/';
    const item=prefix+'saved-001.hor', index=prefix+'index.txt';
    await key('Space','Figure-eight');
    await key('2',"Lagrange's triangle");
    await key('s','Saved saved-001');
    const saved=await page.evaluate(([item,index])=>[localStorage.getItem(item),localStorage.getItem(index)], [item,index]);
    if (!saved[0] || !saved[1] || Buffer.from(saved[1],'base64').toString().trim()!=='saved-001')
        throw Error('Missing persisted scenario/index');
    fs.writeFileSync(path.join(out,'three-saved.hor'),Buffer.from(saved[0],'base64'));
    await snap('saved');
    result.beforeReload=await page.evaluate(()=>window.horizonEvidence);
    if (result.beforeReload.errors.length || !result.beforeReload.frames || result.beforeReload.adapter?.[2])
        throw Error('GPU failure before scenario reload');
    await page.reload({waitUntil:'domcontentloaded'});
    await page.waitForFunction(()=>window.horizonEvidence.frames>0);
    await key('Space','Figure-eight');
    await key('l','Figure-eight');
    await snap('list');
    await page.evaluate(k=>localStorage.removeItem(k),item);
    await key('3','Could not read saved-001');
    if (!states.at(-1).startsWith('Figure-eight | 3 bodies')) throw Error('Missing save replaced live simulation');
    await key('1','Loaded binary-and-intruder');
    await page.evaluate(k=>localStorage.setItem(k,btoa('let scenario = { bodies: [] };')),item);
    await key('3','Could not read saved-001');
    if (!states.at(-1).startsWith('binary-and-intruder | 3 bodies')) throw Error('Corrupt save replaced live simulation');
    await snap('corrupt');
    await page.evaluate(([k,v])=>localStorage.setItem(k,v),[item,saved[0]]);
    await key('3','Loaded saved-001');
    await page.setViewportSize({width:760,height:520});
    await page.waitForFunction(()=>window.horizonEvidence.sizes.at(-1)==='760x520');
    await page.waitForTimeout(300);
    await snap('loaded-narrow');
    await key('l','saved-001');
    await key('p','Use the browser');
    // Fail the second write only. Exercise the real browser storage error
    // boundary and verify that no unindexed payload or damaged index remains.
    await page.evaluate(index=>{
        const write=Storage.prototype.setItem;
        Storage.prototype.setItem=function(k,v) {
            if (k===index) throw new DOMException('Scenario index quota','QuotaExceededError');
            return write.call(this,k,v);
        };
        window.restoreScenarioWrites=()=>{Storage.prototype.setItem=write;};
    },index);
    try {
        await key('s','Save failed');
        await snap('denied');
        if (!await page.evaluate(([prefix,index,old])=>!localStorage.getItem(prefix+'saved-002.hor') &&
            localStorage.getItem(index)===old,[prefix,index,saved[1]])) throw Error('Failed save was not rolled back');
    } finally { await page.evaluate(()=>window.restoreScenarioWrites()); }
    await key('s','Saved saved-003');
    const entries=await page.evaluate(key=>atob(localStorage.getItem(key)),index);
    if (entries.trim()!=='saved-001\nsaved-003') throw Error('Scenario index did not recover');
    await page.setViewportSize({width:1280,height:800});
    await page.waitForFunction(()=>window.horizonEvidence.sizes.at(-1)==='1280x800');
}

function exampleFor(route) {
    if (route==='checks'||route.startsWith('check-')||['terminal','render-scale','gamepads'].includes(route)) return 'gallery2d';
    if (route==='device-loss' || route==='audio') return 'web_canvas';
    if (route==='ime' || route==='ime-dom') return 'hello_desktop_app';
    return route;
}

// The gallery binds J to jump, L to fire and J+K to special. Sample
// the solid right edge of each action rectangle, outside the changing text.
async function checkKeyboardPad(page,result) {
    result.pad=[];
    const observe=async (label,expected)=>{
        const mark=await page.evaluate(()=>window.horizonEvidence.frames);
        await page.waitForFunction(n=>window.horizonEvidence.frames>=n+2,mark);
        const png=await page.screenshot({path:path.join(out,'gamepads-'+label+'.png')});
        const colors=await page.evaluate(async data=>{
            const image=await createImageBitmap(new Blob([Uint8Array.from(atob(data),c=>c.charCodeAt(0))],{type:'image/png'}));
            const ctx=new OffscreenCanvas(image.width,image.height).getContext('2d',{willReadFrequently:true});
            ctx.drawImage(image,0,0);
            const rgb=[0,1,2].map(i=>Array.from(ctx.getImageData(382+i*165,218,1,1).data).slice(0,3));
            image.close();
            return rgb;
        },png.toString('base64'));
        result.pad.push({label,colors});
        const actual=colors.map(([r,g,b])=>g>r+55 && g>b+15 ? '1' : b>r+15 && b>g+10 ? '0' : '?').join('');
        if (actual!==expected) throw Error('Keyboard pad '+label+': expected '+expected+' got '+actual);
    };
    await observe('idle','000');
    await page.keyboard.down('j');
    await observe('jump','100');
    await page.keyboard.down('k');
    // GamepadBindings.IsActive gives the larger chord priority over J.
    await observe('combo','001');
    await page.keyboard.up('j');
    await page.keyboard.up('k');
    await page.keyboard.down('l');
    await observe('fire','010');
    await page.keyboard.up('l');
    await observe('released','000');
}

async function checkDock(page,result) {
    result.dock=[];
    await page.locator('#horizon-canvas').evaluate(c=>c.setAttribute('data-workflow','active'));
    await page.mouse.move(125,100);
    const sample=async label=>{
        await page.waitForFunction(()=>document.querySelector('canvas').dataset.dock);
        const raw=await page.locator('canvas').getAttribute('data-dock');
        const [x,y,ratio,width,saved]=raw.split(',');
        const data=await page.locator('canvas').evaluate(c=>({...c.dataset}));
        const tabs={};
        for(const row of data.tabs.split(';')){
            const [name,index,tx,ty,active]=row.split(',');
            tabs[name]={index,x:Number(tx),y:Number(ty),active:active==='true'};
        }
        const read={file:data.file,bytes:Number(data.documentBytes),tabs,x:Number(x),y:Number(y),ratio:Number(ratio),
            width:Number(width),saved:saved==='true'};
        if (!(read.ratio>0 && read.ratio<1 && read.width>0)) throw Error('Invalid dock geometry '+raw);
        result.dock.push({label,...read});
        await page.screenshot({path:path.join(out,'dock-'+label+'.png')});
        return read;
    };
    const chord=async key=>{
        await page.keyboard.down('Control');
        try {
            await page.keyboard.press(key,{delay:100});
            await page.waitForTimeout(160);
        } finally { await page.keyboard.up('Control'); }
    };
    const initial=await sample('initial');
    if(initial.saved) throw Error('Unexpected initial snapshot');
    await chord('s');
    const saved=await sample('saved');
    if(!saved.saved) throw Error('No actual snapshot saved');
    await page.mouse.move(saved.x,saved.y);
    await page.mouse.down();
    try {
        await page.waitForTimeout(120);
        await page.mouse.move(saved.x+85,saved.y,{steps:12});
        await page.waitForTimeout(200);
    } finally { await page.mouse.up(); }
    const moved=await sample('moved');
    if(!(moved.width>saved.width+45 && moved.ratio>saved.ratio)) throw Error('Splitter did not grow Explorer');
    await chord('l');
    const restored=await sample('restored');
    if(Math.abs(restored.ratio-saved.ratio)>0.0001 || Math.abs(restored.width-saved.width)>1)
        throw Error('Explorer geometry not restored');
    await page.mouse.click(78,143);
    await page.waitForTimeout(250);
    const lib=await sample('lib');
    if (lib.file!=='src/lib.rs' || lib.bytes===initial.bytes) throw Error('Explorer did not open lib.rs');
    await page.mouse.click(440,120);
    await chord('a');
    await page.keyboard.press('z');
    await page.waitForTimeout(200);
    const changed=await sample('changed');
    if (changed.bytes!==1) throw Error('Editor did not replace the selection');
    await chord('z');
    const undo=await sample('undo');
    if (undo.bytes!==lib.bytes) throw Error('Undo did not restore document length');
    const {editor,inspector}=undo.tabs;
    if (editor.index===inspector.index) throw Error('Expected separate initial groups');
    await page.mouse.move(inspector.x,inspector.y);
    await page.mouse.down();
    try {
        await page.mouse.move(editor.x,editor.y+200,{steps:24});
        await page.waitForTimeout(220);
    } finally { await page.mouse.up(); }
    await page.waitForTimeout(200);
    const merged=await sample('merged');
    if (merged.tabs.editor.index!==merged.tabs.inspector.index || !merged.tabs.inspector.active)
        throw Error('Inspector did not dock into editor group');
    for (const name of ['editor','inspector']) {
        const tab=merged.tabs[name];
        await page.mouse.click(tab.x,tab.y);
        await page.waitForTimeout(180);
        const current=await sample(name);
        if(!current.tabs[name].active) throw Error('Inactive tab '+name);
    }
    await chord('l');
    const original=await sample('split-again');
    if (original.tabs.editor.index===original.tabs.inspector.index || original.file!==lib.file)
        throw Error('Failed to restore split layout with current document');
    await page.setViewportSize({width:960,height:640});
    await page.waitForFunction(()=>window.horizonEvidence.sizes.at(-1)==='960x640');
    const narrow=await sample('narrow');
    if (!(narrow.width<original.width && Math.abs(narrow.ratio-original.ratio)<0.0001))
        throw Error('Resize lost the saved split ratio');
}

async function verify(browser, route) {
    const check = route === 'checks' || route.startsWith('check-');
    const scene = ['terminal','render-scale','gamepads'].includes(route);
    const example = exampleFor(route);
    if (!matrix.includes(example) || !/^[a-z0-9_-]+$/.test(route)) throw Error('Unknown route ' + route);
    const url = new URL(base);
    url.searchParams.set('example', example);
    if (route==='device-loss') url.searchParams.set('loss-probe','1');
    if (route==='audio') url.searchParams.set('audio-probe','1');
    if (scene) {
        url.searchParams.set('scene',route);
        url.searchParams.set('seed',seed);
    }
    if (check) {
        url.searchParams.set(route === 'checks' ? 'checks' : 'check', route);
        url.searchParams.set('seed', seed);
    }
    const viewport=process.env.HORIZON_DESIGN_VIEW==='1' ? {width:1600,height:900} : {width:1280,height:800};
    const context = checkTabs ? browser.contexts()[0] : await browser.newContext({viewport});
    const page = checkTabs ? context.pages()[0] : await context.newPage();
    if (checkTabs) await page.setViewportSize({width:1280,height:800});
    // Prevent the verification page from fetching anything outside its package.
    await context.route('**/*', r => new URL(r.request().url()).origin === base.origin
        ? r.continue() : r.abort('blockedbyclient'));
    page.setDefaultTimeout(15000);
    const result = {route, url:url.href, browser:browser.version(), errors:[], warnings:[], warningDetails:[], browserWarnings:[], resources:[], hashes:{}, platform:process.platform, started:new Date().toISOString()};
    const fail = message => { if (result.errors.length < 20) result.errors.push(String(message).slice(0, 1800)); };
    page.on('pageerror', e => fail(e.stack || e.message));
    page.on('crash', () => fail('Page crashed'));
    const log=await context.newCDPSession(page);
    log.on('Log.entryAdded',({entry})=>{
        if(entry.level==='warning') {
            const {source,text,url,lineNumber,timestamp}=entry;
            result.browserWarnings.push({source,text,url,lineNumber,timestamp});
        }
    });
    await log.send('Log.enable');
    page.on('console', m => {
        if (m.type() === 'error') fail(m.text());
        if (m.type() === 'warning') {
            result.warnings.push(m.text());
            result.warningDetails.push({text:m.text(),location:m.location(),time:new Date().toISOString()});
        }
    });
    page.on('response', r => {
        const file = new URL(r.url()).pathname;
        result.resources.push([file,r.status()]);
        if (!r.ok() && r.status()!==304) fail(file + ' HTTP ' + r.status());
    });
    await page.addInitScript(() => {
        const obs = window.horizonEvidence = { devices:[], losses:[], frames:0, errors:[], sizes:[], inputs:[], visibilityEvents:[] };
        document.addEventListener('visibilitychange', e => {
            obs.visibilityEvents.push({state:document.visibilityState, trusted:e.isTrusted, frames:obs.frames});
        });
        const track = (obj, key, observe) => {
            const original = obj[key];
            obj[key] = function(...args) {
                const value = Reflect.apply(original, this, args);
                observe(value, this);
                return value;
            };
        };
        if (window.AudioNode && new URL(location.href).searchParams.has('audio-probe')) {
            // Observe only this page's production output. The analyser has no
            // outgoing connection. Edge itself is muted by the child process.
            const connect=AudioNode.prototype.connect;
            AudioNode.prototype.connect=function(...args) {
                const value=Reflect.apply(connect,this,args);
                if (args[0]===this.context.destination && !obs.signal) {
                    const analyser=this.context.createAnalyser();
                    Reflect.apply(connect,this,[analyser]);
                    analyser.fftSize=4096;
                    const data=new Float32Array(analyser.fftSize);
                    const signal=obs.signal={node:this.constructor.name,sampleRate:this.context.sampleRate, peak:0, state:'', readings:0};
                    const sample=()=>{
                        analyser.getFloatTimeDomainData(data);
                        signal.state=this.context.state;
                        signal.readings++;
                        for (const level of data) signal.peak=Math.max(signal.peak,Math.abs(level));
                        requestAnimationFrame(sample);
                    };
                    sample();
                }
                return value;
            };
        }
        if (window.GPUAdapter) track(GPUAdapter.prototype, 'requestDevice', (promise, adapter) => {
            obs.adapter = [adapter.info?.vendor, adapter.info?.architecture, adapter.info?.isFallbackAdapter];
            promise.then(device => {
                const index=obs.devices.push(obs.adapter)-1;
                if (new URL(location.href).searchParams.has('loss-probe')) window.probeDevice=device;
                device.lost.then(info=>obs.losses.push({index,reason:info.reason,message:info.message}));
                device.addEventListener('uncapturederror', event => {
                    if (obs.errors.length < 10) obs.errors.push(event.error.message);
                });
            }, error => obs.errors.push(String(error)));
        });
        if (window.GPUCanvasContext) track(GPUCanvasContext.prototype, 'getCurrentTexture', texture => {
            obs.frames++;
            const size = texture.width + 'x' + texture.height;
            if (obs.sizes.at(-1) !== size && obs.sizes.length < 50) obs.sizes.push(size);
        });
        for (const type of ['focus','blur','pointerdown','keydown','wheel','drop','compositionstart','compositionupdate','compositionend','beforeinput','paste'])
            document.addEventListener(type, e => {
                if (obs.inputs.length < 256) obs.inputs.push([type, e.target.tagName, e.key, e.isTrusted]);
            },true);
    });
    try {
        await page.goto(url.href, {waitUntil:'domcontentloaded'});
        await page.waitForFunction(() => document.documentElement.dataset.horizonState === 'error' ||
            window.horizonEvidence.frames > 0, null, {timeout:45000});
        const state = () => page.evaluate(() => document.documentElement.dataset.horizonState);
        if (await state() !== 'error' && check) {
            if (route !== 'checks') {
                await page.waitForFunction(() => window.horizonEvidence.frames >= 3 ||
                    ['passed','failed','error','incomplete'].includes(document.documentElement.dataset.horizonState));
                await page.screenshot({path:path.join(out,route+'-scene.png')});
            }
            await page.waitForFunction(() => ['passed','failed','error','incomplete'].includes(
                document.documentElement.dataset.horizonState), null,
                {timeout:route === 'checks' ? 300000 : 140000, polling:250});
        } else if (await state() !== 'error') {
            await page.waitForTimeout(450);
            if (scene) {
                await page.locator('#horizon-canvas').evaluate(c=>c.setAttribute('data-workflow','active'));
                if (route==='terminal') await checkTerminal(page,result,out);
                else if (route==='gamepads') await checkKeyboardPad(page,result);
                else await checkScaleSteps(page,result,out);
            }
            if (route === 'gameplay2d' || route === 'hello_game') {
                // A functioning swap chain alone missed a failed dungeon scene
                // whose detached sprites still animated on a black background.
                const observe = async stage => {
                    const png = await page.screenshot({path:path.join(out,route+'-'+stage+'.png')});
                    return page.evaluate(async data => {
                        const bytes = Uint8Array.from(atob(data), c => c.charCodeAt(0));
                        const bitmap = await createImageBitmap(new Blob([bytes], {type:'image/png'}));
                        const {width:w, height:h} = bitmap;
                        const ctx = new OffscreenCanvas(w,h).getContext('2d');
                        ctx.drawImage(bitmap,0,0);
                        bitmap.close();
                        const pixels = ctx.getImageData(0,0,w,h).data;
                        let edges=0, blue=0, xSum=0, lit=0;
                        for (let y=160;y<h-100;y+=3) for (let x=120;x<w-120;x+=3) {
                            const i=4*(y*w+x);
                            if (Math.abs(pixels[i+12]-pixels[i])+Math.abs(pixels[i+13]-pixels[i+1])+
                                Math.abs(pixels[i+14]-pixels[i+2])>15) edges++;
                            if (pixels[i+2]>200 && pixels[i]<90) {blue++; xSum+=x;}
                            if (Math.max(pixels[i],pixels[i+1],pixels[i+2])>64) lit++;
                        }
                        return {edges, lit, playerX:blue ? xSum/blue : null};
                    },png.toString('base64'));
                };
                const start=await observe('start');
                await page.keyboard.down('d');
                await page.waitForTimeout(620);
                await page.keyboard.up('d');
                await page.keyboard.press('f');
                await page.waitForTimeout(500);
                const direct=await observe('toggle');
                result.world={start,direct};
                if (route==='gameplay2d' && (start.edges<100 || direct.edges<100 || direct.lit<=start.lit))
                    fail('Missing dungeon tiles or unlit map transition');
                if (route==='hello_game' && (start.playerX===null || direct.playerX===null || direct.playerX<=start.playerX+20))
                    fail('Player did not move right');
                await page.keyboard.press('f');
                await page.waitForTimeout(450);
            }
            if (route==='device-loss') {
                // Destroy only this isolated page's own WebGPU device. A lost
                // promise by itself is insufficient: require a new live device.
                await page.screenshot({path:path.join(out,'before-destroy.png')});
                await page.evaluate(()=>window.probeDevice.destroy());
                await page.waitForFunction(()=>window.horizonEvidence.losses.some(x=>x.reason==='destroyed'));
                await page.waitForFunction(()=>window.horizonEvidence.devices.length>=2);
                const mark=await page.evaluate(()=>window.horizonEvidence.frames);
                await page.waitForFunction(n=>window.horizonEvidence.frames>n+2,mark);
            }
            if (route==='audio') {
                await page.waitForFunction(()=>window.horizonEvidence.signal?.readings>=2,null,{timeout:8000});
                result.beforeSound=await page.evaluate(()=>window.horizonEvidence.signal.peak);
                if (result.beforeSound!==0) fail('Expected silence before input');
                await page.keyboard.press('Space');
                await page.waitForFunction(()=>window.horizonEvidence.signal.state==='running' &&
                    window.horizonEvidence.signal.peak>0.001,null,{timeout:8000});
            }
            if (route==='ime' || route==='ime-dom') {
                await page.setViewportSize({width:960,height:640});
                await page.waitForFunction(()=>window.horizonEvidence.sizes.at(-1)==='960x640');
                await page.mouse.click(230,137);
                // EditContext is an EventTarget separate from the document.
                // Observe the real context attached by the focused widget.
                result.editContextSupported=await page.evaluate(()=>typeof EditContext==='function');
                if (route==='ime-dom' && result.editContextSupported) throw Error('EditContext still supported');
                if (route==='ime') await page.waitForFunction(()=>document.activeElement?.editContext, null,{timeout:6000});
                await page.evaluate(()=>{
                    const target=document.activeElement.editContext;
                    if (!target) return;
                    for (const type of ['compositionstart','textupdate','compositionend'])
                        target.addEventListener(type,e=>window.horizonEvidence.inputs.push(
                            [type,'EditContext',e.data ?? e.text,e.isTrusted]));
                });
                const phrase='\u65e5\u672c\u8a9e';
                const ime=await context.newCDPSession(page);
                try {
                    await ime.send('Input.imeSetComposition',{text:'\u306b',selectionStart:1,selectionEnd:1});
                    await ime.send('Input.imeSetComposition',{text:phrase,selectionStart:3,selectionEnd:3});
                    await page.waitForFunction(()=>window.horizonEvidence.inputs.some(([name,,,trusted])=>
                        (name==='textupdate' || name==='compositionupdate') && trusted),null,{timeout:4000});
                    await page.screenshot({path:path.join(out,'ime-preedit.png')});
                    await ime.send('Input.insertText',{text:phrase});
                } finally { await ime.detach(); }
                await page.keyboard.press('Enter');
                await page.mouse.click(55,15);
                await page.waitForTimeout(250);
                await page.mouse.click(80,70);
                await page.waitForTimeout(600);
                result.committed=await page.evaluate(()=>{
                    const data=atob(localStorage.getItem('horizon:state/HelloDesktopApp/tasks.txt')||'');
                    return new TextDecoder().decode(Uint8Array.from(data,c=>c.charCodeAt(0)));
                });
                if (!result.committed.endsWith('9\n'+phrase) || result.committed.split(phrase).length!==2) fail('IME text not committed to saved tasks');
            }
            if (route === 'dock_workspace') await checkDock(page,result);
            if (route === 'three_body') await checkThreeBody(page,result,out);
            if (route === 'hello_desktop_app') {
                await page.setViewportSize({width:960,height:640});
                await page.waitForFunction(()=>window.horizonEvidence.sizes.at(-1)==='960x640');
                await page.mouse.click(230,137);
                await page.keyboard.type('Browser workflow');
                await page.keyboard.press('Enter');
                await page.mouse.click(606,137);
                await page.waitForTimeout(1300);
                // Use the production File popup. Escape must leave the tasks untouched.
                const menu = async () => {
                    await page.mouse.click(55,15);
                    await page.waitForTimeout(250);
                };
                const popup = async name => page.screenshot({clip:{x:34,y:34,width:258,height:100},
                    path:path.join(out,'notes-'+name+'.png')});
                const closed=await popup('closed');
                await menu();
                const opened=await popup('open');
                await page.keyboard.press('Escape');
                await page.waitForTimeout(300);
                const dismissed=await popup('dismissed');
                if (opened.equals(closed) || opened.equals(dismissed))
                    throw Error('File popup did not open and dismiss');
                await menu();
                await page.mouse.click(80,70);
                await page.waitForFunction(()=>{
                    const data=atob(localStorage.getItem('horizon:state/HelloDesktopApp/tasks.txt')||'');
                    return data.startsWith('Horizon tasks 1\n') && data.includes('16\nBrowser workflow')
                        && data.includes('Finished background job #1 at ');
                });
                result.savedTasks=await page.evaluate(()=>atob(localStorage.getItem('horizon:state/HelloDesktopApp/tasks.txt')));
                await page.screenshot({path:path.join(out,'hello-saved.png')});
                await page.keyboard.press('Escape');
                for (const [width,height] of [[960,640],[640,480],[1280,800]]) {
                    const size = width+'x'+height;
                    await page.setViewportSize({width,height});
                    await page.waitForFunction(want => window.horizonEvidence.sizes.at(-1) === want, size);
                    await page.waitForTimeout(250);
                    if (width !== 1280) await page.screenshot({path:path.join(out,route+'-'+size+'.png')});
                }
            }
            if (route === 'web_canvas') {
                await checkLanguages(page,result,out);
                if (checkTabs) await checkVisibility(page,result).catch(e=>fail(e.message));
                await page.screenshot({path:path.join(out,'canvas-before.png')});
                result.resizeSteps=[];
                const sizes = process.env.HORIZON_CANVAS_STRESS==='1'
                    ? Array(4).fill([[960,640],[641,481],[430,740],[1280,800]]).flat() : [];
                for(const [width,height] of [...sizes,[960,640]]) {
                    await page.setViewportSize({width,height});
                    await page.waitForFunction(size=>window.horizonEvidence.sizes.at(-1)===size,width+'x'+height);
                    const frames=await page.evaluate(()=>window.horizonEvidence.frames);
                    await page.waitForFunction(n=>window.horizonEvidence.frames>n,frames);
                    result.resizeSteps.push([width,height,frames]);
                }
                await page.locator('canvas').evaluate(c => c.blur());
                if (await page.evaluate(() => document.activeElement?.tagName === 'CANVAS'))
                    fail('Canvas did not release focus');
                await page.mouse.click(420,330);
                await page.keyboard.press('Space');
                await page.mouse.wheel(0,120);
                await page.keyboard.press('g');
                await page.keyboard.press('p');
                // Deliver a browser drag through Edge's input domain. No DOM event injection.
                const file = path.join(out,'web-brush.txt');
                fs.writeFileSync(file,'1.77');
                const drag = await context.newCDPSession(page);
                try {
                    for (const type of ['dragEnter','dragOver','drop'])
                        await drag.send('Input.dispatchDragEvent',{type,x:430,y:310,
                            data:{items:[],files:[file],dragOperationsMask:1}});
                } finally { await drag.detach(); }
                await page.waitForFunction(()=>document.querySelector('#horizon-canvas').dataset.brushPreset==='1.77');
                result.drop=await page.locator('#horizon-canvas').getAttribute('data-brush-preset');
                await page.waitForTimeout(350);
                if (!result.resources.some(([file,status]) => file.endsWith('/brush.txt') && status===200))
                    fail('No successful brush fetch');
            }
            await page.screenshot({path:path.join(out,route+'.png')});
        }
    } catch (e) { fail(e.message); }
    try {
        Object.assign(result, await page.evaluate(() => {
            const {errors:gpuErrors, ...observed} = window.horizonEvidence;
            return {
                ...observed, state:document.documentElement.dataset.horizonState,
                focus:document.activeElement?.tagName, visibility:document.visibilityState,
                fatal:document.querySelector('#webgpu-error')?.hidden ? null : document.querySelector('#webgpu-error')?.innerText,
                report:document.querySelector('#horizon-report')?.textContent || null,
                gpuErrors
            };
        }));
        if (route==='web_canvas') {
            for (const type of ['blur','focus','pointerdown','keydown','wheel','drop']) {
                if (!result.inputs?.some(([event,target,,trusted]) => event===type && target==='CANVAS' && trusted))
                    fail('Missing trusted canvas ' + type);
            }
        }
        if (result.report) {
            result.report = JSON.parse(result.report);
            save(route+'-report',result.report);
        }
        if ((route==='ime' || route==='ime-dom') && !['compositionstart','compositionend'].every(type=>
                result.inputs?.some(([event,,,trusted])=>event===type && trusted)))
            fail('Missing trusted IME composition events');
        if (route!=='device-loss' && result.losses?.length) fail('Unexpected device loss');
        if (!result.frames || !result.adapter?.[0] || !result.adapter[1] || result.adapter[2] !== false ||
            /swiftshader|software|llvmpipe|warp/i.test(result.adapter.join(' ')) || result.gpuErrors?.length || result.fatal)
            fail('WebGPU frame, adapter or error check failed');
        if (check) {
            const r=result.report;
            const expected = route === 'checks' ? expectedChecks : new Set([route]);
            if (!r || r.seed !== seed || !Array.isArray(r.checks)) {
                fail('Missing report or wrong seed');
            } else {
                const ids = new Set(r.checks.map(c => c.id));
                if (ids.size !== r.checks.length || ids.size !== expected.size ||
                    [...expected].some(id => !ids.has(id))) fail('Missing, unexpected or repeated case');
                for (const field of ['count','passed','failed','skipped']) {
                    if (r.checks.reduce((total,c) => total+c[field],0) !== r[field])
                        fail('Inconsistent gallery total for '+field);
                }
                for (const c of r.checks) {
                    if (c.count <= 0 || c.count !== c.passed+c.failed || c.passes?.length !== c.passed ||
                        c.failures?.length !== c.failed || c.skips?.length !== c.skipped)
                        fail(c.id+' assertion records disagree with totals');
                }
                for (const c of r.checks) {
                    const has = key=>c.passes.some(text=>text.includes(key));
                    if (c.id==='check-render-scale') {
                        if (!has('CAS 40%') || !has('CAS prepass')) fail('Missing 40% CAS prepass');
                        for (const [mode,size] of [['Fsr1','16x12 -> 32x24'],['Gsr1','18x9 -> 40x20']]) {
                            for (const sharp of ['0 (default)','0 worst','1 worst']) {
                                const key=mode+' '+size+' sharpness '+sharp;
                                if (!has(key)) fail('Missing offscreen comparison '+key);
                            }
                        }
                    }
                    if (c.id==='check-surface') for (const cycle of [1,2,3]) {
                        for (const stage of ['Offline five offscreen submissions','Resized fresh opaque colour','RepeatAttach original image still draws']) {
                            if (!has('cycle '+cycle+' '+stage)) fail('Missing surface cycle '+cycle+' '+stage);
                        }
                    }
                }
                if (result.state !== 'passed' || r.failed !== 0 || r.skipped !== 0 || r.passed !== r.count)
                    fail('Gallery '+result.state+' with '+r.failed+' failures and '+r.skipped+' skips');
            }
        } else if (result.focus!=='CANVAS' || result.state!==(example==='gallery2d' ? 'running' : 'initialized')) fail('Canvas not initialized and focused');
    } catch (e) { fail(e.message); }
    if (result.errors.length && !page.isClosed())
        await page.screenshot({path:path.join(out,route+'-failure.png'),timeout:5000}).catch(()=>{});
    if (process.env.HORIZON_WEB_MANIFEST)
        result.hashes=JSON.parse(fs.readFileSync(process.env.HORIZON_WEB_MANIFEST,'utf8'));
    // Drain protocol messages before recording diagnostics, including events
    // that arrived while collecting the screenshot or the gallery report.
    await log.send('Runtime.evaluate',{expression:'void 0'}).catch(e=>fail(e.message));
    const finalGpu=await page.evaluate(()=>({errors:window.horizonEvidence.errors,
        losses:window.horizonEvidence.losses})).catch(e=>{fail(e.message);return null;});
    if (finalGpu) {
        result.gpuErrors=finalGpu.errors;
        result.losses=finalGpu.losses;
        if (result.gpuErrors.length) fail('Uncaptured GPU errors');
        if (result.losses.length>(route==='device-loss'?1:0)) fail('Unexpected GPU device loss');
    }
    if (result.browserWarnings.length && !result.warnings.length) fail('DevTools warning without console event');
    if (local) {
        const bundle=example+'/'+example+'.js';
        const source=fs.readFileSync(path.join(process.env.CARGO_TARGET_DIR,'web',bundle),'utf8');
        if (createHash('sha256').update(source).digest('hex')!==result.hashes[bundle]) fail('Bundle changed during run');
        result.diagnostics=require('./browser-diagnostics.cjs').classify(result,new URL(bundle,base).href,source);
    }
    if (result.warnings.length) fail('Browser warnings: '+result.warnings.join(' | '));
    result.finished=new Date().toISOString();
    save(route,result);
    console.log(route,result.state,result.frames,result.errors.length,result.errors[0]?.slice(0,180));
    if (result.errors.length) process.exitCode=1;
    if (!checkTabs) await context.close();
}

(async () => {
    let child, browser, profile;
    const flags=['--mute-audio','--disable-background-networking','--disable-extensions','--disable-sync',
        '--disable-component-update','--disable-default-apps','--no-first-run',
        '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1'];
    if (routes.includes('ime-dom')) {
        if (routes.length!==1) throw Error('Use a separate DOM composition profile');
        flags.push('--disable-blink-features=EditContext');
    }
    const server=local ? await servePackages() : null;
    try {
        if (checkTabs) {
            if (routes.length!==1 || routes[0]!=='web_canvas') throw Error('Tab verification requires web_canvas only');
            // New Playwright contexts emulate focus even while another tab is active.
            // Own a temporary Edge profile and attach without those overrides.
            const exe=path.join(process.env['ProgramFiles(x86)'],'Microsoft','Edge','Application','msedge.exe');
            profile=fs.mkdtempSync(path.join(require('node:os').tmpdir(),'horizon-canvas-'));
            child=require('node:child_process').spawn(exe,[...flags,'--user-data-dir='+profile,'--no-first-run',
                '--no-default-browser-check','--disable-background-mode','--remote-debugging-port=0','about:blank'],{stdio:'ignore', windowsHide:true});
            const portFile=path.join(profile,'DevToolsActivePort');
            for (let i=0;i<100 && !fs.existsSync(portFile);i++) await new Promise(r=>setTimeout(r,100));
            const [port,endpoint]=fs.readFileSync(portFile,'utf8').trim().split(/\r?\n/);
            browser=await chromium.connectOverCDP('ws://127.0.0.1:'+port+endpoint,{noDefaults:true,timeout:10000});
        } else {
            browser=await chromium.launch({args:flags,channel:process.env.HORIZON_BROWSER_CHANNEL || 'msedge',headless:true});
        }
        for (const route of routes) {
            let timer;
            const deadline = new Promise((_, reject) => {
                timer=setTimeout(()=>reject(Error('Browser deadline exceeded for '+route)),
                    route==='checks' ? 370000 : route.startsWith('check-') ? 210000 : 90000);
            });
            try { await Promise.race([verify(browser,route),deadline]); }
            catch (e) {
                save(route+'-aborted',{route,error:e.stack,hashes:local?JSON.parse(fs.readFileSync(process.env.HORIZON_WEB_MANIFEST)):null});
                process.exitCode=1;
                console.error(route,e.message);
                if (e.message.includes('deadline')) break;
            } finally { clearTimeout(timer); }
        }
    } finally {
        if (server) { server.close(); server.closeAllConnections(); }
        if (browser && child) {
            const session=await browser.newBrowserCDPSession().catch(()=>null);
            if (session) await session.send('Browser.close').catch(()=>{});
        }
        if (browser) await browser.close().catch(()=>{});
        if (child) {
            for (let i=0;i<50 && child.exitCode===null;i++) await new Promise(r=>setTimeout(r,100));
            if (child.exitCode===null) child.kill();
        }
        if (profile && path.dirname(profile)===path.resolve(require('node:os').tmpdir()) &&
            path.basename(profile).startsWith('horizon-canvas-')) {
            fs.rmSync(profile,{recursive:true,force:true,maxRetries:5,retryDelay:250});
        }
    }
})().catch(e=>{console.error(e);process.exitCode=1;});
