// A browser compiles a pipeline on the thread that puts every page on the screen, all of them when they are first used.
// For the renderer of a 3D scene that is seconds in which the page stands still. Pipelines that are asked for with
// `create...PipelineAsync` are compiled beside it, but the renderer needs them at once.
//
// So the renderer, or a part of it that a later scene needs first, is made twice. In the rehearsal every pipeline is only
// ordered, and nothing that is drawn with it does anything. When all have come it is made in earnest, and the browser
// finds that it has each of them already.

let restore = null;
let coming = [];

export function beginRehearsal() {
    const kept = [];
    const replace = (owner, name, by) => {
        const old = owner[name];
        owner[name] = by;
        kept.push(() => { owner[name] = old; });
    };
    const device = GPUDevice.prototype;
    for (const kind of ["Compute", "Render"]) {
        const order = device[`create${kind}PipelineAsync`];
        replace(device, `create${kind}Pipeline`, function (descriptor) {
            // What is wrong with one is said when it is made in earnest.
            coming.push(order.call(this, descriptor).catch(() => null));
            return {};
        });
    }
    for (const name of ["setPipeline", "dispatchWorkgroups", "dispatchWorkgroupsIndirect"]) {
        replace(GPUComputePassEncoder.prototype, name, () => {});
    }
    restore = () => kept.reverse().forEach(back => back());
}

// What it gives is `over` once all are there, and has them. As long as somebody has them the browser knows them.
export function endRehearsal() {
    restore?.();
    restore = null;
    const all = { over: false, pipelines: [] };
    Promise.all(coming).then(pipelines => Object.assign(all, { over: true, pipelines }));
    coming = [];
    return all;
}
