// Serves the site/ folder for a look: `node scripts/preview.mjs` (PORT sets the port, default 4173).
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../site/", import.meta.url));
const types = { ".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript", ".json": "application/json", ".svg": "image/svg+xml", ".mjs": "text/javascript", ".webp": "image/webp" };

/** The file a request path names inside the site folder. */
export function resolve(url) {
	const path = normalize(decodeURIComponent(new URL(url, "http://x").pathname));
	return join(root, path.endsWith("/") ? `${path}index.html` : path);
}

export function serve(port = Number(process.env.PORT) || 4173) {
	return createServer(async (req, res) => {
		const file = resolve(req.url);
		try {
			
			const body = await readFile(file);
			res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream" }).end(body);
		} catch {
			res.writeHead(404).end("not found");
		}
	}).listen(port);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) serve();
