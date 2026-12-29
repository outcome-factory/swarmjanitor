/**
 * test/_lib/planted-docker.mjs — the planted pair of the Docker image kind, which is no registered rule (an image is no folder
 * or process): one finished image (no container, a registry that still has it, unused for 25 hours) and one live image (a
 * container uses it), on a fake Docker the real pass (src/docker-images.mjs) runs against. `checkDocker` runs the pass and
 * reads back that the finished image went by `docker image rm <id>` and the live one was never touched.
 * `withDocker(rules, check)` adds the kind to a list of registered rules for ops/finds-finished.mjs.
 */

import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { dockerImagesPass, stateFile } from "../../src/docker-images.mjs";

export const DOCKER_KIND = { name: "docker-images" };

const sha = (c) => `sha256:${c.repeat(64)}`;
const SOCK = "/var/fake/.colima/default/docker.sock";
const H = 3_600_000;

export async function checkDocker() {
	const now = Date.now();
	const finished = sha("a");
	const live = sha("b");
	const removed = [];
	const images = [finished, live];
	const run = async (bin, args) => {
		const a = args.slice(2);
		if (bin.endsWith("colima")) return { code: 0, out: "" };
		if (a[0] === "ps") return { code: 0, out: "c1\n" };
		if (a[0] === "container") return { code: 0, out: `${live}\n` };
		if (a[1] === "ls") return { code: 0, out: images.map((i) => `${i}\n`).join("") };
		if (a[1] === "inspect") return { code: 0, out: JSON.stringify(images.map((i) => ({ Id: i, RepoTags: [`planted:${i.slice(7, 10)}`], RepoDigests: [`planted@${i}`], RootFS: { Layers: [sha(i[7] === "a" ? "1" : "2")] } }))) };
		if (a[1] === "rm") {
			removed.push(a[2]);
			images.splice(images.indexOf(a[2]), 1);
			return { code: 0, out: "" };
		}
		return { code: 1, out: "" };
	};
	const dir = mkdtempSync(join(tmpdir(), "planted-docker-"));
	writeFileSync(stateFile(dir), JSON.stringify({ hosts: { [SOCK]: { [finished]: now - 25 * H } } }));
	const records = [];
	await dockerImagesPass({ dir, now, lowSpace: true, report: { act: (r) => records.push(r) }, deps: { sockets: () => [SOCK], docker: "/bin/docker", colima: "/bin/colima", run, fetchImpl: async () => ({ status: 200, headers: new Map() }), freeBytes: () => 0, sleep: async () => {} } });
	return { finishedActed: removed.includes(finished) && records.length === 1 && records[0].act === "remove", keepStays: !removed.includes(live) && images.includes(live), record: records[0] };
}

/** `rules` and `check` with the Docker image kind added. */
export function withDocker(rules, check) {
	return { rules: [...rules, DOCKER_KIND], check: (rule) => (rule.name === DOCKER_KIND.name ? checkDocker() : check(rule)) };
}
