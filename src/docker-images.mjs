/**
 * src/docker-images.mjs — the Docker images that no container uses and a registry still has. Coding work pulls images and
 * leaves them; this clears one when, while space is low, all of this holds:
 *   - no container uses it, running or stopped;
 *   - it was pulled from a registry (it has a registry digest), so it can be pulled again;
 *   - no other image is built on it;
 *   - the registry it came from confirms now that it still has the same digest;
 *   - it has been unused for 24 hours. Docker does not say when an image became unused, so the engine records when it first
 *     saw it unused (`docker-images.json` in the settings folder).
 * It is not a folder rule, since an image is no folder: the slow loop calls `dockerImagesPass` once a walk. It reads only the
 * Dockers that already run (a socket that exists), starts no Docker and no virtual machine, and ends at its time limit.
 * Containers, volumes, networks and the virtual machine are never touched: a volume can hold the only copy of data.
 * The verdict on one image is `judgeImage`, pure: the cases of test/docker-cases/ are judged the same by the Rust engine
 * (rust/src/dockerimages.rs). An image goes with `docker image rm <id>` (no force), one at a time; the virtual machine of a
 * Colima then gives its free blocks back (`fstrim`), and the bytes counted as freed are what the Mac's disk shows.
 */

import { execFile } from "node:child_process";
import { existsSync, readdirSync, realpathSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { platform } from "./platform/index.mjs";
import { readJson, writeJson } from "./state-file.mjs";

export const DOCKER_RULE = "docker-images";

export const DOCKER_MARKS = {
	unusedMs: 24 * 60 * 60_000,
	// The most a pass runs, all Dockers together: a Docker that does not answer never holds the slow loop longer.
	passMs: 60_000,
	execMs: 15_000,
	registryMs: 8_000,
	trimMs: 120_000,
	// The slow loop looks at most this often, so a walk of seconds starts no program every time.
	lookEveryMs: 5 * 60_000,
	settleMs: 1000,
};

export const stateFile = (dir) => join(dir, "docker-images.json");

/**
 * Why an image stays for a reason that needs no question to a registry, or null. `image`: `{ used, digests, hasChild,
 * layersKnown, unusedSince }`; `ctx`: `{ now, lowSpace, unusedMs }`. The order is the rust engine's too.
 */
export function localKeep(image, { now, lowSpace, unusedMs = DOCKER_MARKS.unusedMs }) {
	if (!lowSpace) return "space-not-low";
	if (image.used) return "in-use";
	if (!image.digests?.length) return "no-digest";
	if (!image.layersKnown) return "layers-unknown";
	if (image.hasChild) return "base-of-another";
	if (image.unusedSince == null) return "not-seen-unused";
	if (now - image.unusedSince < unusedMs) return "too-new";
	return null;
}

/** The verdict on one image: `{ keep: <reason> }` or `{ remove: true }`. `image.registry` is what the registry answered. */
export function judgeImage(image, ctx) {
	const local = localKeep(image, ctx);
	if (local) return { keep: local };
	if (image.registry !== "same") return { keep: image.registry === "gone" ? "registry-gone" : image.registry === "signin" ? "registry-signin" : "registry-unanswered" };
	return { remove: true };
}

/** `ref` ("name@sha256:…") as `{ host, path, digest }`; the host is the registry the name belongs to. Null for a ref with no digest. */
export function parseDigestRef(ref) {
	const at = String(ref).lastIndexOf("@");
	if (at < 1 || !/^sha256:[0-9a-f]{64}$/.test(ref.slice(at + 1))) return null;
	const name = ref.slice(0, at);
	const digest = ref.slice(at + 1);
	const parts = name.split("/");
	const named = parts.length > 1 && (/[.:]/.test(parts[0]) || parts[0] === "localhost");
	if (named) return { host: parts[0], path: parts.slice(1).join("/"), digest };
	const hub = "registry-1.docker.io";
	return { host: hub, path: parts.length === 1 ? `library/${name}` : name, digest };
}

const MANIFESTS = ["application/vnd.oci.image.index.v1+json", "application/vnd.oci.image.manifest.v1+json", "application/vnd.docker.distribution.manifest.list.v2+json", "application/vnd.docker.distribution.manifest.v2+json"].join(", ");

/** The `key="value"` pairs of a Bearer challenge. */
const challenge = (text) => Object.fromEntries([...String(text ?? "").matchAll(/(\w+)="([^"]*)"/g)].map((m) => [m[1], m[2]]));

/**
 * Asks the registry of `ref` whether it still has that digest: "same", "gone", "signin" or "unanswered". The only things sent
 * are the image name and digest (in the address) and, when the registry asks for a token to read a public name, the name in
 * the token request. No credential is ever sent, so a registry that wants a sign-in answers "signin", and an image that needs
 * one is kept.
 */
export async function checkRegistry(ref, { fetchImpl = fetch, timeoutMs = DOCKER_MARKS.registryMs } = {}) {
	const r = parseDigestRef(ref);
	if (!r) return "unanswered";
	const url = `https://${r.host}/v2/${r.path}/manifests/${r.digest}`;
	const ask = async (target, headers = {}, method = "HEAD") => {
		try {
			return await fetchImpl(target, { method, headers, redirect: "follow", signal: AbortSignal.timeout(timeoutMs) });
		} catch {
			return null;
		}
	};
	const verdict = (res) => (!res ? "unanswered" : res.status === 200 ? "same" : res.status === 404 ? "gone" : res.status === 401 || res.status === 403 ? "signin" : "unanswered");
	let res = await ask(url, { Accept: MANIFESTS });
	if (res?.status !== 401) return verdict(res);
	const c = challenge(res.headers?.get?.("www-authenticate"));
	if (!c.realm || !/^bearer/i.test(String(res.headers.get("www-authenticate")))) return "signin";
	const scope = `repository:${r.path}:pull`;
	const tokenUrl = new URL(c.realm);
	if (tokenUrl.protocol !== "https:") return "unanswered";
	if (c.service) tokenUrl.searchParams.set("service", c.service);
	tokenUrl.searchParams.set("scope", scope);
	const tokenRes = await ask(tokenUrl.href, {}, "GET");
	if (!tokenRes) return "unanswered";
	if (tokenRes.status === 401 || tokenRes.status === 403) return "signin";
	if (tokenRes.status !== 200) return "unanswered";
	let token;
	try {
		const body = await tokenRes.json();
		token = body.token ?? body.access_token;
	} catch {
		return "unanswered";
	}
	if (!token) return "signin";
	res = await ask(url, { Accept: MANIFESTS, Authorization: `Bearer ${token}` });
	return verdict(res);
}

/** The unix sockets of the Dockers that run: a socket that exists, never one that would have to be started. */
export function dockerSockets(home = homedir()) {
	const found = new Set([join(home, ".docker", "run", "docker.sock"), "/var/run/docker.sock"]);
	try {
		for (const profile of readdirSync(join(home, ".colima"))) found.add(join(home, ".colima", profile, "docker.sock"));
	} catch {}
	try {
		const metaDir = join(home, ".docker", "contexts", "meta");
		for (const d of readdirSync(metaDir)) {
			const host = readJson(join(metaDir, d, "meta.json"))?.Endpoints?.docker?.Host;
			if (typeof host === "string" && host.startsWith("unix://")) found.add(host.slice("unix://".length));
		}
	} catch {}
	const real = new Map();
	for (const s of found) {
		try {
			if (statSync(s).isSocket()) real.set(realpathSync(s), s);
		} catch {}
	}
	return [...real.values()];
}

const PROGRAMS = { docker: ["/opt/homebrew/bin/docker", "/usr/local/bin/docker", "/usr/bin/docker"], colima: ["/opt/homebrew/bin/colima", "/usr/local/bin/colima"] };
const program = (name) => PROGRAMS[name].find((p) => existsSync(p)) ?? null;

/** Runs a program and gives `{ code, out }`; never throws. */
export function run(bin, args, { timeoutMs }) {
	return new Promise((done) => {
		execFile(bin, args, { encoding: "utf8", timeout: timeoutMs, maxBuffer: 64 * 1024 * 1024 }, (err, out) => done({ code: err ? (typeof err.code === "number" ? err.code : 1) : 0, out: out ?? "" }));
	});
}

/** The Colima profile whose virtual machine holds the Docker at `sock`, or null when it is not a Colima's. */
export const colimaProfile = (sock) => /\/\.colima\/([^/]+)\/docker\.sock$/.exec(sock)?.[1] ?? null;

/** `{ id, digests, layers, name }` of each image `inspect` (the JSON of `docker image inspect`) names. */
function readImages(text) {
	let list;
	try {
		list = JSON.parse(text);
	} catch {
		return null;
	}
	if (!Array.isArray(list)) return null;
	return list.filter((i) => typeof i?.Id === "string").map((i) => ({ id: i.Id, digests: Array.isArray(i.RepoDigests) ? i.RepoDigests : [], layers: Array.isArray(i.RootFS?.Layers) ? i.RootFS.Layers : null, name: i.RepoTags?.[0] ?? i.RepoDigests?.[0] ?? i.Id }));
}

/** True when image `b` is built on image `a`: its layers begin with all of a's and it has more. */
const builtOn = (b, a) => b.layers.length > a.layers.length && a.layers.every((l, i) => b.layers[i] === l);

const lines = (text) => text.split("\n").map((l) => l.trim()).filter(Boolean);

/**
 * One pass over the Dockers that run. It records when each unused image was first seen unused, and removes the ones that
 * pass `judgeImage` while space is low (`lowSpace`; `stillLow()` is asked before each removal). Gives
 * `{ hosts, seen, removed, kept, freedBytes, stopped }`: `kept` counts the keeps by reason; `stopped` is "time" when the time
 * limit ended it. `report.act(record)` gets each removal. Never throws.
 */
export async function dockerImagesPass({ dir, now = Date.now(), lowSpace, stillLow = () => lowSpace, report = null, deps = {}, marks = DOCKER_MARKS } = {}) {
	const d = {
		sockets: () => dockerSockets(),
		docker: program("docker"),
		colima: program("colima"),
		run,
		fetchImpl: fetch,
		freeBytes: () => platform.diskSpace().freeBytes,
		sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
		clock: Date.now,
		touch: () => {},
		...deps,
	};
	const out = { hosts: 0, seen: 0, removed: 0, kept: {}, freedBytes: 0, stopped: null };
	const began = d.clock();
	const left = () => marks.passMs - (d.clock() - began);
	const keep = (why) => (out.kept[why] = (out.kept[why] ?? 0) + 1);
	if (!d.docker) return out;
	const sockets = d.sockets();
	if (!sockets.length) return out;
	const state = readJson(stateFile(dir)) ?? {};
	state.hosts = state.hosts && typeof state.hosts === "object" ? state.hosts : {};
	let changed = false;
	for (const sock of sockets) {
		if (left() <= 0) {
			out.stopped = "time";
			break;
		}
		const cli = async (args, ms = marks.execMs) => d.run(d.docker, ["-H", `unix://${sock}`, ...args], { timeoutMs: Math.max(1, Math.min(ms, left())) });
		const ps = await cli(["ps", "-aq", "--no-trunc"]);
		if (ps.code !== 0) continue;
		const containers = lines(ps.out);
		const usedIds = new Set();
		if (containers.length) {
			const used = await cli(["container", "inspect", "--format", "{{.Image}}", ...containers]);
			if (used.code !== 0) continue;
			for (const id of lines(used.out)) usedIds.add(id);
		}
		const ls = await cli(["image", "ls", "-aq", "--no-trunc"]);
		if (ls.code !== 0) continue;
		const ids = [...new Set(lines(ls.out))];
		const inspected = ids.length ? await cli(["image", "inspect", ...ids]) : { code: 0, out: "[]" };
		const images = inspected.code === 0 ? readImages(inspected.out) : null;
		if (!images) continue;
		out.hosts += 1;
		out.seen += images.length;
		const first = state.hosts[sock] ?? {};
		const next = {};
		for (const i of images) if (!usedIds.has(i.id)) next[i.id] = first[i.id] ?? now;
		if (JSON.stringify(next) !== JSON.stringify(first)) {
			state.hosts[sock] = next;
			changed = true;
		}
		const candidates = images.filter((i) => !usedIds.has(i.id)).sort((a, b) => next[a.id] - next[b.id]);
		let before = null;
		let removedHere = 0;
		const records = [];
		for (const i of candidates) {
			if (left() <= 0) {
				out.stopped = "time";
				break;
			}
			const image = { used: false, digests: i.digests, layersKnown: Boolean(i.layers?.length), hasChild: Boolean(i.layers?.length) && images.some((b) => b !== i && b.layers && builtOn(b, i)), unusedSince: next[i.id], registry: undefined };
			const ctx = { now, lowSpace, unusedMs: marks.unusedMs };
			const early = localKeep(image, ctx);
			if (early) {
				keep(early);
				continue;
			}
			image.registry = await checkRegistry(i.digests[0], { fetchImpl: d.fetchImpl, timeoutMs: Math.max(1, Math.min(marks.registryMs, left())) });
			const v = judgeImage(image, ctx);
			if (v.keep) {
				keep(v.keep);
				continue;
			}
			if (!stillLow()) {
				keep("space-not-low");
				break;
			}
			before ??= d.freeBytes();
			d.touch();
			const rm = await cli(["image", "rm", i.id]);
			const record = { act: "remove", subject: "docker image", target: i.name, rule: DOCKER_RULE, why: "no container uses it and its registry still has it", done: rm.code === 0, ...(rm.code === 0 ? {} : { refused: "docker did not remove it" }) };
			if (rm.code === 0) {
				removedHere += 1;
				out.removed += 1;
				delete next[i.id];
				changed = true;
			} else keep("docker-refused");
			records.push(record);
		}
		if (removedHere) {
			// The virtual machine gives the free blocks back, then the Mac's own disk says what came back.
			const profile = colimaProfile(sock);
			if (profile && d.colima) await d.run(d.colima, ["ssh", ...(profile === "default" ? [] : ["-p", profile]), "--", "sudo", "fstrim", "-a"], { timeoutMs: marks.trimMs });
			if (marks.settleMs > 0) await d.sleep(marks.settleMs);
			const after = d.freeBytes();
			const freed = before != null && after != null ? Math.max(0, after - before) : null;
			if (freed != null) out.freedBytes += freed;
			const last = [...records].reverse().find((r) => r.done);
			if (last) last.freedBytes = freed;
		}
		if (removedHere) state.hosts[sock] = next;
		for (const r of records) report?.act(r);
	}
	if (changed) {
		try {
			writeJson(stateFile(dir), state);
		} catch {}
	}
	return out;
}

/** True when the state file of `dir` holds a first-seen time for the image (tests). */
export const firstSeen = (dir, sock, id) => readJson(stateFile(dir))?.hosts?.[sock]?.[id] ?? null;
