// How much slower than a quiet dev machine this machine is right now, for the tests whose time bound is a wall-clock
// time of work that uses the CPU: a shared CI runner under load takes longer for the same work, and the bound must not
// fail the work for the load. The factor is 1 on a quiet machine, never under 1 and never over 4; the bound a test
// checks stays what it says when the machine is quiet.

const BASE_MS = 40;

function spin() {
	let x = 1;
	for (let i = 0; i < 20_000_000; i++) x = (Math.imul(x, 1103515245) + 12345) | 0;
	return x;
}

/** The smallest of three timings of one fixed piece of CPU work, divided by the time a quiet machine takes. */
export function speedFactor() {
	let best = Infinity;
	for (let i = 0; i < 3; i++) {
		const from = process.hrtime.bigint();
		spin();
		best = Math.min(best, Number(process.hrtime.bigint() - from) / 1e6);
	}
	return Math.min(4, Math.max(1, best / BASE_MS));
}
