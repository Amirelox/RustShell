import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { CanvasError, createCanvas, joinSession } from '@github/copilot-sdk/extension';
import declaration from './extension.json' with { type: 'json' };
import { createDashboardServer } from './dashboard-server.mjs';
import { readSnapshot, resumeLoop, stopLoop } from './loop-state.mjs';

const extensionDir = path.dirname(fileURLToPath(import.meta.url));
const defaultWorkspaceRoot = path.resolve(extensionDir, '..', '..', '..');
const instances = new Map();
let sessionRef = null;

function log(message) {
	try {
		sessionRef?.log?.(message);
	} catch {
		// logging must never break the dashboard
	}
}

function isDirectory(candidate) {
	try {
		return fs.statSync(candidate).isDirectory();
	} catch {
		return false;
	}
}

function resolveWorkspaceRoot(candidate) {
	if (typeof candidate === 'string' && candidate.trim() !== '') {
		const resolved = path.resolve(candidate);
		if (!isDirectory(resolved)) {
			throw new CanvasError('INVALID_WORKSPACE', `Workspace root does not exist: ${candidate}`);
		}
		return resolved;
	}
	if (!isDirectory(defaultWorkspaceRoot)) {
		throw new CanvasError('INVALID_WORKSPACE', 'Cannot resolve the workspace root for the loop dashboard.');
	}
	return defaultWorkspaceRoot;
}

function rootForAction(instanceId, input) {
	const instance = instances.get(instanceId);
	if (instance) {
		return instance.workspaceRoot;
	}
	return resolveWorkspaceRoot(input?.workspaceRoot);
}

async function openDashboard({ instanceId, input }) {
	const requestedRoot = resolveWorkspaceRoot(input?.workspaceRoot);
	const existing = instances.get(instanceId);
	if (existing && existing.workspaceRoot === requestedRoot) {
		return existing.dashboard.url;
	}
	if (existing) {
		instances.delete(instanceId);
		await existing.dashboard.close();
	}
	const dashboard = await createDashboardServer({ workspaceRoot: requestedRoot, log });
	instances.set(instanceId, { workspaceRoot: requestedRoot, dashboard });
	log(`RustShell loop dashboard opened for ${requestedRoot} at ${dashboard.url}`);
	return dashboard.url;
}

async function closeDashboard({ instanceId }) {
	const existing = instances.get(instanceId);
	if (!existing) {
		return;
	}
	instances.delete(instanceId);
	await existing.dashboard.close();
}

const actionHandlers = {
	loop_status: async ({ instanceId, input }) => readSnapshot(rootForAction(instanceId, input)),
	stop_loop: async ({ instanceId, input }) => {
		const root = rootForAction(instanceId, input);
		const reason =
			typeof input?.reason === 'string' && input.reason.trim() !== ''
				? input.reason.trim().slice(0, 200)
				: 'Zatrzymano przez dashboard';
		const snapshot = stopLoop(root, reason);
		log(`Loop stop requested from dashboard: ${reason}`);
		return snapshot;
	},
	resume_loop: async ({ instanceId, input }) => {
		const root = rootForAction(instanceId, input);
		const snapshot = resumeLoop(root, 'Dashboard');
		log('Loop resumed from dashboard');
		return snapshot;
	},
};

const session = await joinSession({
	canvases: declaration.canvases.map((canvas) =>
		createCanvas({
			...canvas,
			actions: (canvas.actions ?? []).map((action) => ({
				...action,
				handler: actionHandlers[action.name],
			})),
			open: openDashboard,
			onClose: closeDashboard,
		}),
	),
});
sessionRef = session;
