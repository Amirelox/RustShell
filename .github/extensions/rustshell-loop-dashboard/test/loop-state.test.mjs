import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, test } from 'node:test';
import { createDashboardServer } from '../dashboard-server.mjs';
import { getLoopPaths, parseBacklog, parseJournal, parseLock, readSnapshot, resumeLoop, stopLoop } from '../loop-state.mjs';

const tempDirs = [];

function makeWorkspace() {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'rustshell-loop-test-'));
	tempDirs.push(dir);
	fs.mkdirSync(getLoopPaths(dir).dir, { recursive: true });
	return dir;
}

function writeFixture(workspace) {
	const paths = getLoopPaths(workspace);
	fs.writeFileSync(
		paths.state,
		JSON.stringify({
			status: 'running',
			mode: 'continuous',
			iteration: 2,
			activeTask: 'T-002',
			branch: 'agent/improvement-loop',
			consecutiveFailures: 1,
			lastTask: 'T-001',
			heartbeatAt: '2026-12-15T20:50:00+01:00',
		}),
	);
	fs.writeFileSync(
		paths.activity,
		JSON.stringify({
			version: 1,
			iteration: 2,
			taskId: 'T-002',
			phase: 'implement',
			detail: 'Refactorer naprawia worker',
			agents: [
				{
					id: 'a-1',
					agent: 'Tester',
					taskId: 'T-002',
					iteration: 2,
					phase: 'test-first',
					status: 'running',
					detail: 'Pisanie testu',
					startedAt: '2026-12-15T20:49:00+01:00',
				},
			],
			events: [{ at: '2026-12-15T20:49:00+01:00', iteration: 2, taskId: 'T-002', kind: 'agent-start', agent: 'Tester', message: 'start' }],
		}),
	);
	fs.writeFileSync(
		paths.backlog,
		`# Backlog\n\n### T-001 — Pierwsze zadanie\n- Priorytet: P0\n- Źródło: Bug Auditor\n- Status: done\n- Iteracja / commit: 1 / \`abc1234\`\n\n### T-002 — Drugie zadanie\n- Priorytet: P0\n- Źródło: Bug Auditor\n- Status: in_progress\n- Dowód: \`src/fsops.rs:333\`\n- Problem: Błąd workera\n`,
	);
	fs.writeFileSync(
		paths.journal,
		`# Journal\n\n## Iteracja 1 — pierwsza\n- Commit: abc1234\n\n## Iteracja 2 — druga\n- W toku\n`,
	);
	fs.writeFileSync(paths.lock, 'iteration=2\ntask=T-002\nstarted=2026-12-15T20:49:00+01:00\nupdated=2026-12-15T20:49:00+01:00\n');
}

afterEach(() => {
	while (tempDirs.length > 0) {
		fs.rmSync(tempDirs.pop(), { recursive: true, force: true });
	}
});

test('parseBacklog extracts task fields and statuses', () => {
	const tasks = parseBacklog(
		'### T-010 — Tytuł zadania\n- Priorytet: P1\n- Źródło: Architect\n- Status: ready\n- Dowód: `src/main.rs:10`\n- Problem: Opis problemu\n',
	);
	assert.equal(tasks.length, 1);
	assert.deepEqual(tasks[0], {
		id: 'T-010',
		title: 'Tytuł zadania',
		priority: 'P1',
		status: 'ready',
		source: 'Architect',
		commit: '',
		evidence: '`src/main.rs:10`',
		problem: 'Opis problemu',
	});
});

test('parseJournal returns newest entries first', () => {
	const parsed = parseJournal('# Journal\n\n## Starszy\n- a\n\n## Nowszy\n- b\n');
	assert.equal(parsed.totalEntries, 2);
	assert.equal(parsed.entries[0].title, 'Nowszy');
	assert.equal(parsed.entries[0].body, '- b');
	assert.equal(parsed.entries[1].title, 'Starszy');
});

test('parseLock reports stale locks', () => {
	const now = Date.parse('2026-12-15T21:30:00+01:00');
	const fresh = parseLock('iteration=2\ntask=T-002\nstarted=2026-12-15T21:25:00+01:00\n', now);
	assert.equal(fresh.stale, false);
	const stale = parseLock('iteration=2\ntask=T-002\nstarted=2026-12-15T20:00:00+01:00\n', now);
	assert.equal(stale.stale, true);
});

test('readSnapshot merges state, activity, backlog, journal, STOP and lock', () => {
	const workspace = makeWorkspace();
	writeFixture(workspace);
	const snapshot = readSnapshot(workspace);
	assert.equal(snapshot.status, 'running');
	assert.equal(snapshot.state.iteration, 2);
	assert.equal(snapshot.activity.agents.length, 1);
	assert.equal(snapshot.backlog.tasks.length, 2);
	assert.equal(snapshot.backlog.counts.done, 1);
	assert.equal(snapshot.backlog.counts.in_progress, 1);
	assert.equal(snapshot.journal.totalEntries, 2);
	assert.equal(snapshot.lock.task, 'T-002');
	assert.equal(snapshot.stop.active, false);
	assert.deepEqual(snapshot.errors, []);
});

test('readSnapshot survives a missing loop directory', () => {
	const workspace = fs.mkdtempSync(path.join(os.tmpdir(), 'rustshell-loop-empty-'));
	tempDirs.push(workspace);
	const snapshot = readSnapshot(workspace);
	assert.equal(snapshot.status, 'unknown');
	assert.equal(snapshot.state, null);
	assert.equal(snapshot.activity.agents.length, 0);
	assert.equal(snapshot.backlog.total, 0);
	assert.equal(snapshot.lock, null);
});

test('stopLoop writes STOP, stops state and cancels running agents', () => {
	const workspace = makeWorkspace();
	writeFixture(workspace);
	const snapshot = stopLoop(workspace, 'Test stop');
	assert.equal(snapshot.status, 'stopped');
	assert.equal(snapshot.stop.active, true);
	assert.equal(snapshot.state.status, 'stopped');
	assert.ok(snapshot.state.stoppedAt);
	const tester = snapshot.activity.agents.find((agent) => agent.agent === 'Tester');
	assert.equal(tester.status, 'cancelled');
	assert.equal(snapshot.activity.events.at(-1).kind, 'stop');
	assert.ok(fs.existsSync(getLoopPaths(workspace).stop));
});

test('resumeLoop clears STOP and lock, restores continuous mode and journals', () => {
	const workspace = makeWorkspace();
	writeFixture(workspace);
	stopLoop(workspace, 'Test stop');
	const snapshot = resumeLoop(workspace, 'Test');
	const paths = getLoopPaths(workspace);
	assert.equal(snapshot.status, 'running');
	assert.equal(snapshot.state.mode, 'continuous');
	assert.equal(snapshot.state.stoppedAt, null);
	assert.equal(snapshot.state.consecutiveFailures, 0);
	assert.equal(snapshot.stop.active, false);
	assert.equal(fs.existsSync(paths.stop), false);
	assert.equal(fs.existsSync(paths.lock), false);
	assert.equal(snapshot.activity.events.at(-1).kind, 'resume');
	assert.match(fs.readFileSync(paths.journal, 'utf8'), /Wznowienie/);
});

test('dashboard server serves assets and state, and guards mutations', async () => {
	const workspace = makeWorkspace();
	writeFixture(workspace);
	const server = await createDashboardServer({ workspaceRoot: workspace });
	try {
		const stateResponse = await fetch(`${server.url}api/state`);
		assert.equal(stateResponse.status, 200);
		const state = await stateResponse.json();
		assert.equal(state.status, 'running');
		assert.equal(state.activity.agents.length, 1);

		const htmlResponse = await fetch(server.url);
		assert.equal(htmlResponse.status, 200);
		assert.match(await htmlResponse.text(), /Agent Loop/);

		const crossOrigin = await fetch(`${server.url}api/stop`, {
			method: 'POST',
			headers: { 'Content-Type': 'application/json', Origin: 'https://example.com' },
			body: '{}',
		});
		assert.equal(crossOrigin.status, 403);
		assert.equal(fs.existsSync(getLoopPaths(workspace).stop), false);

		const stopResponse = await fetch(`${server.url}api/stop`, {
			method: 'POST',
			headers: { 'Content-Type': 'application/json', Origin: server.url.replace(/\/$/, '') },
			body: JSON.stringify({ reason: 'test' }),
		});
		assert.equal(stopResponse.status, 200);
		const stopped = await stopResponse.json();
		assert.equal(stopped.status, 'stopped');
		assert.equal(stopped.stop.active, true);

		const resumeResponse = await fetch(`${server.url}api/resume`, {
			method: 'POST',
			headers: { 'Content-Type': 'application/json', Origin: server.url.replace(/\/$/, '') },
			body: '{}',
		});
		assert.equal(resumeResponse.status, 200);
		const resumed = await resumeResponse.json();
		assert.equal(resumed.status, 'running');
		assert.equal(resumed.stop.active, false);
	} finally {
		await server.close();
	}
});
