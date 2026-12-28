// Docker images no container uses and a registry still has (src/docker-images.mjs): the shared judge cases, the pass over a
// fake Docker (every keep reason, a volume, a stopped container, a stopped Docker, the time limit) and the registry question.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { DOCKER_MARKS, checkRegistry, colimaProfile, dockerImagesPass, firstSeen, judgeImage, parseDigestRef } from "../src/docker-images.mjs";

const HEX = (c) => `sha256:${c.repeat(64)}`;
const NOW = 1_800_000_000_000;
const H = 3_600_000;
const SOCK = "/var/fake/.colima/default/docker.sock";

test("docker-images: every shared case gives its verdict (the Rust engine judges the same file)", () => {
	const cases = JSON.parse(readFileSync(new URL("./docker-cases/images.json", import.meta.url), "utf8"));
	assert.ok(cases.length >= 10);
	for (const c of cases) {
		const v = judgeImage(c.image, { now: c.now, lowSpace: c.lowSpace, unusedMs: c.unusedMs });
		assert.deepEqual(v, c.expect.remove ? { remove: true } : { keep: c.expect.keep }, c.name);
	}
});

/** A fake Docker: `images` are `{ id, tag, digest, layers, used }`; `containers` hold the image ids they use. */
function world({ images, containers = [], rmFails = [] }) {
	const calls = [];
	const removed = [];
	const run = async (bin, args) => {
		calls.push([bin, ...args]);
		const a = args.slice(2);
		if (bin.endsWith("colima")) return { code: 0, out: "" };
		if (a[0] === "ps") return { code: 0, out: containers.map((c, i) => `c${i}\n`).join("") };
		if (a[0] === "container" && a[1] === "inspect") return { code: 0, out: containers.map((c) => `${c}\n`).join("") };
		if (a[0] === "image" && a[1] === "ls") return { code: 0, out: images.map((i) => `${i.id}\n`).join("") };
		if (a[0] === "image" && a[1] === "inspect")
			return { code: 0, out: JSON.stringify(images.map((i) => ({ Id: i.id, RepoTags: [i.tag], RepoDigests: i.digest ? [`${i.tag.split(":")[0]}@${i.digest}`] : [], RootFS: { Layers: i.layers ?? [HEX("1")] } }))) };
		if (a[0] === "image" && a[1] === "rm") {
			if (rmFails.includes(a[2])) return { code: 1, out: "" };
			removed.push(a);
			return { code: 0, out: "" };
		}
		return { code: 1, out: "" };
	};
	return { run, calls, removed };
}

const answer = (status) => async () => ({ status, headers: new Map(), json: async () => ({}) });
const deps = (w, extra = {}) => ({ sockets: () => [SOCK], docker: "/bin/docker", colima: "/bin/colima", run: w.run, fetchImpl: answer(200), freeBytes: () => 1000, sleep: async () => {}, ...extra });
const img = (id, extra = {}) => ({ id: HEX(id), tag: `app${id}:1`, digest: HEX("d"), ...extra });

async function twice(w, extra = {}) {
	const dir = mkdtempSync(join(tmpdir(), "dk-"));
	const first = await dockerImagesPass({ dir, now: NOW, lowSpace: true, deps: deps(w, extra) });
	const second = await dockerImagesPass({ dir, now: NOW + 25 * H, lowSpace: true, deps: deps(w, extra) });
	return { dir, first, second };
}

test("docker-images: an unused image its registry still has goes after a day of being seen unused, by id, with no force", async () => {
	const w = world({ images: [img("a")] });
	const { dir, first, second } = await twice(w);
	assert.equal(first.removed, 0);
	assert.deepEqual(first.kept, { "too-new": 1 });
	assert.equal(firstSeen(dir, SOCK, HEX("a")), null, "removed, so its record is gone");
	assert.equal(second.removed, 1);
	assert.deepEqual(w.removed, [["image", "rm", HEX("a")]]);
	assert.ok(!w.calls.some((c) => c.includes("-f") || c.includes("--force") || c.includes("prune")));
});

test("docker-images: the first sight of an unused image is recorded at that time", async () => {
	const w = world({ images: [img("a")] });
	const dir = mkdtempSync(join(tmpdir(), "dk-"));
	await dockerImagesPass({ dir, now: NOW, lowSpace: true, deps: deps(w) });
	assert.equal(firstSeen(dir, SOCK, HEX("a")), NOW);
	await dockerImagesPass({ dir, now: NOW + H, lowSpace: true, deps: deps(w) });
	assert.equal(firstSeen(dir, SOCK, HEX("a")), NOW, "a later look keeps the first time");
});

test("docker-images: space not low keeps it, though it was seen long ago", async () => {
	const w = world({ images: [img("a")] });
	const dir = mkdtempSync(join(tmpdir(), "dk-"));
	await dockerImagesPass({ dir, now: NOW, lowSpace: false, deps: deps(w) });
	const r = await dockerImagesPass({ dir, now: NOW + 48 * H, lowSpace: false, deps: deps(w) });
	assert.equal(r.removed, 0);
	assert.deepEqual(r.kept, { "space-not-low": 1 });
});

test("docker-images: a running or a stopped container keeps its image, and a volume is never asked about", async () => {
	const w = world({ images: [img("a"), img("b")], containers: [HEX("a")] });
	const { second } = await twice(w);
	assert.equal(second.kept["in-use"] ?? 0, 0, "a used image is no candidate: it is not judged unused");
	assert.deepEqual(w.removed, [["image", "rm", HEX("b")]]);
	assert.ok(!w.calls.some((c) => c.some((x) => /^(volume|network|system|container)$/.test(x) && x !== "container") || c.includes("volume")), "no volume, network or system command");
	assert.ok(w.calls.some((c) => c.includes("-aq")), "stopped containers are listed too (ps -a)");
});

test("docker-images: built here (no registry digest) stays", async () => {
	const w = world({ images: [img("a", { digest: null })] });
	const { second } = await twice(w);
	assert.deepEqual(second.kept, { "no-digest": 1 });
	assert.deepEqual(w.removed, []);
});

test("docker-images: an image another image is built on stays", async () => {
	const w = world({ images: [img("a", { layers: [HEX("1")] }), img("b", { layers: [HEX("1"), HEX("2")] })] });
	const { second } = await twice(w);
	assert.equal(second.kept["base-of-another"], 1);
	assert.deepEqual(w.removed, [["image", "rm", HEX("b")]]);
});

for (const [name, fetchImpl, reason] of [
	["the registry does not answer", async () => { throw new Error("down"); }, "registry-unanswered"],
	["the registry asks for a sign-in", answer(403), "registry-signin"],
	["the registry no longer has the digest", answer(404), "registry-gone"],
]) {
	test(`docker-images: ${name}: the image stays`, async () => {
		const w = world({ images: [img("a")] });
		const { second } = await twice(w, { fetchImpl });
		assert.deepEqual(second.kept, { [reason]: 1 });
		assert.deepEqual(w.removed, []);
	});
}

test("docker-images: a Docker that refuses the removal keeps the image and the pass goes on", async () => {
	const w = world({ images: [img("a"), img("b")], rmFails: [HEX("a")] });
	const { second } = await twice(w);
	assert.equal(second.removed, 1);
	assert.equal(second.kept["docker-refused"], 1);
});

test("docker-images: with Docker stopped (no socket) a pass starts no program and takes no longer than its limit", async () => {
	const w = world({ images: [img("a")] });
	const t0 = Date.now();
	const r = await dockerImagesPass({ dir: mkdtempSync(join(tmpdir(), "dk-")), now: NOW, lowSpace: true, deps: deps(w, { sockets: () => [] }) });
	assert.equal(w.calls.length, 0);
	assert.deepEqual(r, { hosts: 0, seen: 0, removed: 0, kept: {}, freedBytes: 0, stopped: null });
	assert.ok(Date.now() - t0 < DOCKER_MARKS.passMs);
});

test("docker-images: a socket whose Docker does not answer is skipped, and a pass over the time limit stops there", async () => {
	let t = 0;
	const calls = [];
	const slow = async (bin, args) => {
		calls.push(args);
		t += 30_000;
		return { code: 1, out: "" };
	};
	const r = await dockerImagesPass({ dir: mkdtempSync(join(tmpdir(), "dk-")), now: NOW, lowSpace: true, deps: deps(world({ images: [] }), { sockets: () => ["/a", "/b", "/c", "/d"], run: slow, clock: () => t }) });
	assert.equal(r.stopped, "time");
	assert.equal(calls.length, 2, "the third socket was never asked: 60 seconds were spent");
	assert.equal(r.removed, 0);
});

test("docker-images: the freed bytes are what the Mac's disk shows after the Colima gives its blocks back", async () => {
	const w = world({ images: [img("a")] });
	const dir = mkdtempSync(join(tmpdir(), "dk-"));
	const reads = [1000, 6000];
	const acts = [];
	await dockerImagesPass({ dir, now: NOW, lowSpace: true, deps: deps(w) });
	const r = await dockerImagesPass({ dir, now: NOW + 25 * H, lowSpace: true, report: { act: (a) => acts.push(a) }, deps: deps(w, { freeBytes: () => reads.shift() }) });
	assert.equal(r.freedBytes, 5000);
	assert.equal(acts.length, 1);
	assert.equal(acts[0].freedBytes, 5000);
	assert.ok(w.calls.some((c) => c[0] === "/bin/colima" && c.includes("fstrim")), "the virtual machine was asked to trim");
	assert.equal(colimaProfile(SOCK), "default");
});

test("docker-images: a disk that shows no gain counts no bytes", async () => {
	const w = world({ images: [img("a")] });
	const dir = mkdtempSync(join(tmpdir(), "dk-"));
	await dockerImagesPass({ dir, now: NOW, lowSpace: true, deps: deps(w) });
	const r = await dockerImagesPass({ dir, now: NOW + 25 * H, lowSpace: true, deps: deps(w, { freeBytes: () => 1000 }) });
	assert.equal(r.removed, 1);
	assert.equal(r.freedBytes, 0);
});

test("docker-images: a digest reference names its registry, and a bare name is Docker Hub's library", () => {
	assert.deepEqual(parseDigestRef(`ubuntu@${HEX("a")}`), { host: "registry-1.docker.io", path: "library/ubuntu", digest: HEX("a") });
	assert.deepEqual(parseDigestRef(`ghcr.io/o/n@${HEX("a")}`), { host: "ghcr.io", path: "o/n", digest: HEX("a") });
	assert.deepEqual(parseDigestRef(`localhost:5000/n@${HEX("a")}`), { host: "localhost:5000", path: "n", digest: HEX("a") });
	assert.equal(parseDigestRef("ubuntu"), null);
});

test("docker-images: the registry question sends the name and digest only, follows a bearer challenge with no credential", async () => {
	const seen = [];
	const headers = new Map([["www-authenticate", 'Bearer realm="https://auth.example/token",service="reg"']]);
	const fetchImpl = async (url, opts) => {
		seen.push({ url, headers: opts.headers, method: opts.method });
		if (new URL(url).hostname === "auth.example") return { status: 200, headers: new Map(), json: async () => ({ token: "t" }) };
		return opts.headers.Authorization ? { status: 200, headers: new Map() } : { status: 401, headers };
	};
	assert.equal(await checkRegistry(`app@${HEX("a")}`, { fetchImpl }), "same");
	assert.equal(seen[0].url, `https://registry-1.docker.io/v2/library/app/manifests/${HEX("a")}`);
	assert.equal(seen[1].url, "https://auth.example/token?service=reg&scope=repository%3Alibrary%2Fapp%3Apull");
	assert.ok(seen.every((s) => !("Cookie" in s.headers) && !s.url.includes("@")), "no cookie, no user in an address");
	assert.equal(await checkRegistry(`app@${HEX("a")}`, { fetchImpl: async (u) => (u.startsWith("https://auth") ? { status: 401, headers: new Map() } : { status: 401, headers }) }), "signin");
});

test("docker-images: the planted pair clears the finished image and keeps the live one, through the real pass", async () => {
	const { checkDocker } = await import("./_lib/planted-docker.mjs");
	const r = await checkDocker();
	assert.equal(r.finishedActed, true, JSON.stringify(r.record));
	assert.equal(r.keepStays, true);
});
