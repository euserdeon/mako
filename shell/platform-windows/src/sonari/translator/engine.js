// The page that nobody sees with the translator in it. It has no way out to the network: its words
// come from Sonari and go back to Sonari, and what it reads is in Sonari's own folder.
(() => {
    /// The pairs loaded, the last one used at the end: each takes some 200 MB.
    const loaded = [];
    const MOST = 1;
    const end = one => { if (one.leaves && !one.busy) one.worker.terminate(); };

    function worker(ask) {
        const key = ask.packs.map(pack => pack.id).join('+');
        const at = loaded.findIndex(one => one.key === key);
        const one = at < 0 ? { key, worker: new Worker('worker.js'), busy: 0 } : loaded.splice(at, 1)[0];
        if (at < 0) {
            one.worker.onmessage = ({ data }) => {
                one.busy--;
                chrome.webview.postMessage(data);
                end(one);
            };
            one.worker.onerror = event => {
                event.preventDefault();
                chrome.webview.postMessage({ broken: true });
            };
            // One that has words still answers for them first.
            while (loaded.length >= MOST) {
                const old = loaded.shift();
                old.leaves = true;
                end(old);
            }
            one.worker.postMessage({ load: ask.packs });
        }
        loaded.push(one);
        return one;
    }

    chrome.webview.addEventListener('message', ({ data }) => {
        const one = worker(data);
        one.busy++;
        one.worker.postMessage({ id: data.id, texts: data.texts });
    });
    chrome.webview.postMessage({ ready: true });
})();
