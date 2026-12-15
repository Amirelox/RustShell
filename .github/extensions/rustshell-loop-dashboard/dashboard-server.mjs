import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { readSnapshot, resumeLoop, stopLoop } from './loop-state.mjs';

const ASSETS_DIR = path.join(path.dirname(fileURLToPath(import.meta.url)), 'assets');
const STATIC_ASSETS = new Map([
	['/', { file: 'index.html', type: 'text/html; charset=utf-8' }],
	['/index.html', { file: 'index.html', type: 'text/html; charset=utf-8' }],
	['/assets/app.js', { file: 'app.js', type: 'text/javascript; charset=utf-8' }],
	['/assets/styles.css', { file: 'styles.css', type: 'text/css; charset=utf-8' }],
]);
const MAX_BODY_BYTES = 16 * 1024;

function sendJson(res, statusCode, value) {
	const body = `${JSON.stringify(value)}\n`;
	res.writeHead(statusCode, {
		'Content-Type': 'application/json; charset=utf-8',
		'Content-Length': Buffer.byteLength(body),
		'Cache-Control': 'no-store',
		'X-Content-Type-Options': 'nosniff',
	});
	res.end(body);
}

function sendText(res, statusCode, text) {
	res.writeHead(statusCode, {
		'Content-Type': 'text/plain; charset=utf-8',
		'Content-Length': Buffer.byteLength(text),
		'Cache-Control': 'no-store',
		'X-Content-Type-Options': 'nosniff',
	});
	res.end(text);
}

function readJsonBody(req) {
	return new Promise((resolve, reject) => {
		let size = 0;
		const chunks = [];
		req.on('data', (chunk) => {
			size += chunk.length;
			if (size > MAX_BODY_BYTES) {
				reject(new Error('Request body too large'));
				req.destroy();
				return;
			}
			chunks.push(chunk);
		});
		req.on('end', () => {
			if (chunks.length === 0) {
				resolve({});
				return;
			}
			const text = Buffer.concat(chunks).toString('utf8').trim();
			if (!text) {
				resolve({});
				return;
			}
			try {
				const value = JSON.parse(text);
				if (!value || typeof value !== 'object' || Array.isArray(value)) {
					reject(new Error('JSON body must be an object'));
					return;
				}
				resolve(value);
			} catch {
				reject(new Error('Invalid JSON body'));
			}
		});
		req.on('error', reject);
	});
}

function serveAsset(res, asset, method) {
	let body;
	try {
		body = fs.readFileSync(path.join(ASSETS_DIR, asset.file));
	} catch (error) {
		sendText(res, 500, `Missing dashboard asset: ${asset.file}`);
		return;
	}
	res.writeHead(200, {
		'Content-Type': asset.type,
		'Content-Length': body.length,
		'Cache-Control': 'no-store',
		'X-Content-Type-Options': 'nosniff',
		'Content-Security-Policy':
			"default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'",
	});
	if (method === 'HEAD') {
		res.end();
	} else {
		res.end(body);
	}
}

export function createDashboardServer({ workspaceRoot, log = () => {} }) {
	let port = 0;

	const hostAllowed = (req) => {
		const host = req.headers.host;
		return host === `127.0.0.1:${port}` || host === `localhost:${port}`;
	};
	const originAllowed = (req) => {
		const origin = req.headers.origin;
		if (!origin) {
			return true;
		}
		return origin === `http://127.0.0.1:${port}` || origin === `http://localhost:${port}`;
	};

	const server = http.createServer(async (req, res) => {
		try {
			if (!hostAllowed(req)) {
				sendJson(res, 403, { error: 'Invalid host' });
				return;
			}
			const requestUrl = new URL(req.url ?? '/', `http://127.0.0.1:${port}`);
			const pathname = requestUrl.pathname;

			if (req.method === 'GET' && pathname === '/api/state') {
				sendJson(res, 200, readSnapshot(workspaceRoot));
				return;
			}

			if (req.method === 'POST' && (pathname === '/api/stop' || pathname === '/api/resume')) {
				if (!originAllowed(req) || req.headers['sec-fetch-site'] === 'cross-site') {
					sendJson(res, 403, { error: 'Invalid origin' });
					return;
				}
				const body = await readJsonBody(req);
				if (pathname === '/api/stop') {
					const reason = typeof body.reason === 'string' ? body.reason.slice(0, 200) : 'Zatrzymano przez dashboard';
					sendJson(res, 200, stopLoop(workspaceRoot, reason));
				} else {
					sendJson(res, 200, resumeLoop(workspaceRoot, 'Dashboard'));
				}
				return;
			}

			if ((req.method === 'GET' || req.method === 'HEAD') && STATIC_ASSETS.has(pathname)) {
				serveAsset(res, STATIC_ASSETS.get(pathname), req.method);
				return;
			}

			if (req.method !== 'GET' && req.method !== 'HEAD' && req.method !== 'POST') {
				sendJson(res, 405, { error: 'Method not allowed' });
				return;
			}
			sendJson(res, 404, { error: 'Not found' });
		} catch (error) {
			log(`dashboard request failed: ${error?.stack ?? error}`);
			if (!res.headersSent) {
				sendJson(res, 500, { error: 'Internal dashboard error' });
			} else {
				res.end();
			}
		}
	});

	return new Promise((resolve, reject) => {
		server.once('error', reject);
		server.listen(0, '127.0.0.1', () => {
			port = server.address().port;
			resolve({
				url: `http://127.0.0.1:${port}/`,
				port,
				close: () =>
					new Promise((resolveClose) => {
						if (!server.listening) {
							resolveClose();
							return;
						}
						server.close(() => resolveClose());
						server.closeAllConnections?.();
					}),
			});
		});
	});
}
