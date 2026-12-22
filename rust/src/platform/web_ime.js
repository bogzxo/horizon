// Keep keyboard focus on winit's canvas. EditContext is a transient IME
// buffer only. The widget owns the document, selection and undo history.
export function canvasIme(canvas, send) {
    if (canvas.editContext) return undefined;
    if (!globalThis.EditContext || !('editContext' in canvas))
        return canvasComposition(canvas, send);
    const context = new EditContext();
    let composing = false;
    const active = () => canvas.editContext === context &&
        canvas.ownerDocument.activeElement === canvas && !canvas.ownerDocument.hidden;

    function reset() {
        context.updateText(0, context.text.length, '');
        context.updateSelection(0, 0);
    }
    context.oncompositionstart = e => {
        if (e.isTrusted && active()) composing = true;
    };
    context.ontextupdate = e => {
        if (!e.isTrusted || !active()) return;
        if (composing) {
            // DOM selection offsets are UTF-16. Rust converts them to byte offsets.
            send(false, context.text, context.selectionStart, context.selectionEnd);
        } else {
            // Normal winit keydown prevents default insertion. Direct input from
            // an OS text service can arrive without a corresponding keydown.
            if (e.text) send(true, e.text, 0, 0);
            reset();
        }
    };
    context.oncompositionend = e => {
        if (!e.isTrusted || !composing) return;
        composing = false;
        if (active()) send(true, e.data || '', 0, 0);
        reset();
    };
    function onKey(e) {
        // Let the IME handle candidate selection, including Enter and Escape,
        // before winit consumes the physical key and cancels its default action.
        if (e.isTrusted && active() && (e.isComposing || e.keyCode === 229))
            e.stopImmediatePropagation();
    }
    function cancel() {
        if (composing) send(false, '', 0, 0);
        composing = false;
        reset();
    }
    canvas.addEventListener('keydown', onKey, true);
    canvas.addEventListener('blur', cancel);
    return {
        setActive(enabled) {
            if (enabled && !canvas.editContext) canvas.editContext = context;
            if (!enabled && canvas.editContext === context) {
                cancel();
                canvas.editContext = null;
            }
        },
        caret(x, y, width, height) {
            const bounds = canvas.getBoundingClientRect();
            context.updateControlBounds(bounds);
            context.updateSelectionBounds(new DOMRect(bounds.left + x,
                bounds.bottom - y - height, width, height));
        },
        dispose() {
            this.setActive(false);
            canvas.removeEventListener('keydown', onKey, true);
            canvas.removeEventListener('blur', cancel);
            context.oncompositionstart = context.oncompositionend = context.ontextupdate = null;
        }
    };
}

// Older hosts may deliver DOM composition directly to the focused canvas.
// Do not move focus to an invisible editor: winit would release held keys.
// Hosts without either protocol retain ordinary physical keyboard input.
function canvasComposition(canvas, send) {
    let enabled = false;
    let composing = false;
    function receive(e) {
        if (!enabled || !e.isTrusted || canvas.ownerDocument.hidden ||
            canvas.ownerDocument.activeElement !== canvas) return;
        if (e.type === 'compositionstart') composing = true;
        if (!composing) return;
        if (e.type === 'keydown') {
            if (e.isComposing || e.keyCode === 229) e.stopImmediatePropagation();
            return;
        }
        const value = e.data || '';
        const done = e.type === 'compositionend';
        if (done) composing = false;
        send(done, value, value.length, value.length);
    }
    function cancel() {
        if (composing) send(false, '', 0, 0);
        composing = false;
    }
    const types = ['compositionstart', 'compositionupdate', 'compositionend', 'keydown'];
    for (const type of types) canvas.addEventListener(type, receive, true);
    canvas.addEventListener('blur', cancel);
    return {
        setActive(value) {
            enabled = value;
            if (!enabled) cancel();
        },
        caret() {}, // DOM composition has no candidate rectangle API.
        dispose() {
            for (const type of types) canvas.removeEventListener(type, receive, true);
            canvas.removeEventListener('blur', cancel);
        }
    };
}
