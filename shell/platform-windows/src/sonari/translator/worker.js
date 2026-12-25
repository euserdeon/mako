// Runs Mozilla's Bergamot (`bergamot.js` and `bergamot.wasm`, MPL 2.0) on the packs it is given.
importScripts('bergamot.js');

const ALIGNED = { model: 256, lex: 64, vocab: 64, srcvocab: 64, trgvocab: 64 };
const read = async path => {
    const answer = await fetch(path);
    if (!answer.ok) throw new Error(path);
    return answer.arrayBuffer();
};

let bergamot, service;
let models = [];

function config(model) {
    const said = {
        'beam-size': '1', normalize: '1.0', 'word-penalty': '0', 'max-length-break': '128',
        'mini-batch-words': '1024', workspace: '128', 'max-length-factor': '2.0', 'skip-cost': 'true',
        'cpu-threads': '0', quiet: 'true', 'quiet-translation': 'true',
        'gemm-precision': model.endsWith('intgemm8.bin') ? 'int8shiftAll' : 'int8shiftAlphaAll', alignment: 'soft',
    };
    const room = '            ';
    return `\n${Object.entries(said).map(([key, value]) => `${room}${key}: ${value}\n`).join('')}${room}`;
}

async function load(packs) {
    const wasmBinary = await read('bergamot.wasm');
    bergamot = await new Promise((done, failed) => {
        const made = loadBergamot({
            INITIAL_MEMORY: 41_943_040, print() {}, printErr() {}, wasmBinary, onAbort: failed,
            onRuntimeInitialized: () => Promise.resolve().then(() => done(made)),
        });
    });
    for (const { from, into, files } of packs) {
        const held = {};
        // One after the other: never more than one file twice in memory.
        for (const [kind, path] of Object.entries(files)) {
            const bytes = new Uint8Array(await read(path));
            held[kind] = new bergamot.AlignedMemory(bytes.length, ALIGNED[kind]);
            held[kind].getByteArrayView().set(bytes);
        }
        const vocabularies = new bergamot.AlignedMemoryList();
        for (const kind of ['vocab', 'srcvocab', 'trgvocab']) if (held[kind]) vocabularies.push_back(held[kind]);
        models.push(new bergamot.TranslationModel(from, into, config(files.model), held.model, held.lex ?? null, vocabularies, null));
    }
    service = new bergamot.BlockingService({ cacheSize: 0 });
}

function translate(texts) {
    const messages = new bergamot.VectorString();
    const options = new bergamot.VectorResponseOptions();
    let answers;
    try {
        for (const [, text, html] of texts) {
            messages.push_back(text);
            options.push_back({ qualityScores: false, alignment: true, html });
        }
        answers = models.length === 1 ? service.translate(models[0], messages, options)
            : service.translateViaPivoting(models[0], models[1], messages, options);
        return texts.map(([id], n) => [id, answers.get(n).getTranslatedText()]);
    } finally {
        messages.delete();
        options.delete();
        answers?.delete();
    }
}

/// All of them together; those of a batch that breaks one by one, for only the broken to be lost.
function each(texts) {
    try {
        return translate(texts);
    } catch {
        return texts.flatMap(text => { try { return translate([text]); } catch { return []; } });
    }
}

let ready;
onmessage = async ({ data }) => {
    if (data.load) {
        ready = load(data.load);
        ready.catch(() => {});
        return;
    }
    try {
        await ready;
        postMessage({ id: data.id, texts: each(data.texts) });
    } catch {
        postMessage({ id: data.id, failed: true });
    }
};
