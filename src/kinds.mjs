/**
 * src/kinds.mjs — the plain kinds a dashboard groups folders by. A folder rule names its kind in its own file
 * (`kind: KINDS.caches`), so a new rule never edits the API. A rule with no kind shows as "other".
 */

export const KINDS = {
	worktrees: ["worktrees", "Old worktrees and copies"],
	leftovers: ["leftovers", "Leftovers of finished sessions"],
	caches: ["caches", "Caches and downloads that can be built again"],
	temp: ["temp", "Temporary files"],
	tests: ["tests", "Folders of finished test runs"],
	docker: ["docker", "Docker images that can be pulled again"],
};
export const OTHER_KIND = ["other", "Other folders"];
