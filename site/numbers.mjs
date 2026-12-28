// Reads the totals file and makes the words the page shows. A number that is not read is "not enough data yet", never 0;
// the page does not print those words for it (site/numbers/numbers.js).
export const NOT_ENOUGH = "not enough data yet";
// The Footfall repository by its number, so no owner name is written here. The file is public; the site holds no key.
export const FILE_URL = "https://api.github.com/repositories/1486719858/contents/products/swarmjanitor.json?ref=footfall";

const good = (v) => Number.isInteger(v) && v >= 0;

/** A count as a short number: 987, 1.2k, 45.7k, 1.3m. */
export function short(n) {
	if (n < 1000) return String(n);
	for (const [step, mark] of [[1e6, "m"], [1e3, "k"]]) {
		if (n >= step) {
			const v = n / step;
			return `${v >= 100 ? Math.round(v) : Math.round(v * 10) / 10}${mark}`;
		}
	}
}

/** The words for each number of the page, from the product file (or null). */
export function readNumbers(file) {
	const ok = file && typeof file === "object" && file.status === "ok";
	const pick = (v) => (ok && good(v) ? short(v) : NOT_ENOUGH);
	const g = (group, key) => (ok && file[group] && typeof file[group] === "object" ? file[group][key] : undefined);
	return {
		gb: pick(g("impact", "gb_saved")),
		agents: pick(g("impact", "agents_run")),
		spells: pick(g("impact", "hot_spells_ended")),
		fleet: pick(g("impact", "fleet_size_supported")),
		installs: pick(ok ? file.installs_sending : undefined),
		active: pick(ok ? file.active_installs : undefined),
		users: pick(g("adoption", "unique_users")),
		runs: pick(g("usage", "runs")),
	};
}

/** Fetches the file; any fault gives null, so the page keeps its "not enough data yet" state. */
export async function load(fetchFn = fetch) {
	try {
		const res = await fetchFn(FILE_URL, { headers: { accept: "application/vnd.github.raw+json" } });
		return res.ok ? await res.json() : null;
	} catch {
		return null;
	}
}
