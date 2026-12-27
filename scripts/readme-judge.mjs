// Draws docs/images/judge.svg, the README picture, from docs/images/judge.json. The questions are the judge's, in the
// order docs/rules.md lists them. Run `node scripts/readme-judge.mjs` after a change to the spec; the test rebuilds it.

import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const here = (p) => fileURLToPath(new URL(p, import.meta.url));
const esc = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const FONT = "-apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif";

export function draw(spec) {
	const W = 900, H = 250, n = spec.questions.length, bw = 124, gap = 22, x0 = 24, y = 36, bh = 64;
	const out = [`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${W} ${H}" role="img" lang="en" aria-label="${esc(spec.title)}">`,
		`<title>${esc(spec.title)}</title>`,
		`<rect width="${W}" height="${H}" rx="12" fill="#ffffff" stroke="#d0d7de"/>`,
		`<defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" fill="#57606a"/></marker></defs>`];
	const t = (x, yy, s, size, fill, weight = 400) => `<text x="${x}" y="${yy}" font-family="${FONT}" font-size="${size}" font-weight="${weight}" fill="${fill}" text-anchor="middle">${esc(s)}</text>`;
	out.push(t(W / 2, 22, spec.heading, 13, "#57606a", 600));
	spec.questions.forEach((q, i) => {
		const x = x0 + i * (bw + gap);
		out.push(`<rect x="${x}" y="${y}" width="${bw}" height="${bh}" rx="8" fill="#f6f8fa" stroke="#57606a"/>`);
		out.push(t(x + bw / 2, y + 28, q.ask, 14, "#1f2328", 600), t(x + bw / 2, y + 48, q.note, 12, "#57606a"));
		out.push(`<line x1="${x + bw}" y1="${y + bh / 2}" x2="${x + bw + gap - 2}" y2="${y + bh / 2}" stroke="#57606a" marker-end="url(#a)"/>`);
		out.push(`<line x1="${x + bw / 2}" y1="${y + bh}" x2="${x + bw / 2}" y2="${y + bh + 52}" stroke="#2f6f4e" marker-end="url(#a)"/>`);
		out.push(t(x + bw / 2 + 4, y + bh + 30, q.keepsOn, 12, "#2f6f4e", 600).replace('text-anchor="middle"', 'text-anchor="start"'));
		out.push(`<rect x="${x}" y="${y + bh + 58}" width="${bw}" height="34" rx="8" fill="#e6f4ea" stroke="#2f6f4e"/>`, t(x + bw / 2, y + bh + 80, "Kept", 14, "#1f2328", 600));
	});
	const lx = x0 + n * (bw + gap), lw = W - lx - 24;
	out.push(`<rect x="${lx}" y="${y}" width="${lw}" height="${bh}" rx="8" fill="#fff4d6" stroke="#9a6700"/>`, t(lx + lw / 2, y + 38, "Cleared", 15, "#1f2328", 600));
	out.push(t(W / 2, H - 22, spec.footer, 12, "#57606a"));
	out.push("</svg>");
	return out.join("\n") + "\n";
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	writeFileSync(here("../docs/images/judge.svg"), draw(JSON.parse(readFileSync(here("../docs/images/judge.json"), "utf8"))));
}
