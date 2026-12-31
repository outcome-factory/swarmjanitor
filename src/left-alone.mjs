// The one rule for the left-alone number (gigabytes the walk left alone), shared by the app (src/api.mjs), the score
// check (src/score-check.mjs) and the outside check (src/outside-check.mjs).
//
// measured: every left-alone folder the walk found has a size, so the sum is the number.
// estimated: only some have a size; the mean size of the sized ones times the folders found. It is labelled, never exact.
// With no sized folder there is nothing to measure or estimate from: the number is empty.

/** `found` folders in all, `sized` of them with a size, `bytes` the sum of those sizes. Gives `{ gb, rule, sized, found }`. */
export function leftAlone({ bytes, sized, found }) {
	if (!(sized > 0) || !(found > 0)) return { gb: null, rule: null, sized: sized || 0, found: found || 0 };
	const measured = sized >= found;
	const total = measured ? bytes : (bytes / sized) * found;
	return { gb: Math.round(total / 1e7) / 100, rule: measured ? "measured" : "estimated", sized, found };
}

/** The same from walk rows (status.json): per state, the listed folders when listed, else the count. */
export function leftAloneOfRows(rows) {
	let bytes = 0;
	let sized = 0;
	let found = 0;
	const n = (x) => (Number.isFinite(x) ? x : 0);
	for (const r of rows ?? []) {
		for (const s of ["kept", "never", "backstop"]) {
			bytes += n(r.bytes?.[s]);
			sized += n(r.sized?.[s]);
			found += Array.isArray(r[s]) ? r[s].length : n(r.counts?.[s]);
		}
	}
	return leftAlone({ bytes, sized, found });
}
