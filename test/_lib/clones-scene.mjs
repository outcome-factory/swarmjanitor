/**
 * test/_lib/clones-scene.mjs — made-up clones for the temp-clones tests: a repository with one commit whose "host"
 * remote is a made-up address and whose tracking branch holds that commit, as after a push. No host is asked.
 */

import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { git } from "./git.mjs";

export const HOST_URL = "https://example.test/acme/gadgets.git";

export const newRoot = (tag = "clones-") => realpathSync(mkdtempSync(join(tmpdir(), tag)));

/** A clone at `at` with one pushed commit: tracked `a.txt`, `.gitignore` naming `ignored/`, a host remote, its tracking branch. */
export function hostClone(at, { remote = HOST_URL } = {}) {
	mkdirSync(at, { recursive: true });
	git(at, "init", "-q", "-b", "main");
	writeFileSync(join(at, ".gitignore"), "ignored/\nnode_modules/\n");
	writeFileSync(join(at, "a.txt"), "a\n");
	git(at, "add", ".");
	git(at, "commit", "-q", "-m", "init");
	if (remote) {
		git(at, "remote", "add", "origin", remote);
		git(at, "update-ref", "refs/remotes/origin/main", "HEAD");
	}
	return at;
}

/** One more commit on the current branch of `dir`. */
export function commitMore(dir, name = "more.txt") {
	writeFileSync(join(dir, name), name);
	git(dir, "add", name);
	git(dir, "commit", "-q", "-m", name);
}

export const parentOf = (p) => dirname(p);
