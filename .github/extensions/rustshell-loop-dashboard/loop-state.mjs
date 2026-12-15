import fs from 'node:fs';
import path from 'node:path';

export const LOOP_DIRNAME = '.agent-loop';
export const STALE_LOCK_MS = 10 * 60 * 1000;
const MAX_EVENTS = 200;

export function getLoopPaths(workspaceRoot) {
	const dir = path.join(workspaceRoot, LOOP_DIRNAME);
	return {
		dir,
		state: path.join(dir, 'state.json'),
		activity: path.join(dir, 'activity.json'),
		backlog: path.join(dir, 'backlog.md'),
		journal: path.join(dir, 'journal.md'),
		stop: path.join(dir, 'STOP'),
		lock: path.join(dir, 'lock'),
	};
}

export function nowLocalIso(date = new Date()) {
	const pad = (value) => String(Math.abs(Math.trunc(value))).padStart(2, '0');
	const offsetMinutes = -date.getTimezoneOffset();
	const sign = offsetMinutes >= 0 ? '+' : '-';
	const hours = Math.floor(Math.abs(offsetMinutes) / 60);
	const minutes = Math.abs(offsetMinutes) % 60;
	return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}${sign}${pad(hours)}:${pad(minutes)}`;
}

function readText(filePath) {
	try {
		return fs.readFileSync(filePath, 'utf8');
	} catch (error) {
		if (error && error.code === 'ENOENT') {
			return null;
		}
		throw error;
	}
}

function readJson(filePath) {
	const text = readText(filePath);
	if (text === null || text.trim() === '') {
		return { value: null, error: null };
	}
	try {
		return { value: JSON.parse(text), error: null };
	} catch (error) {
		return { value: null, error: `Nie można odczytać ${path.basename(filePath)}: ${error.message}` };
	}
}

export function writeTextAtomic(filePath, text) {
	const dir = path.dirname(filePath);
	fs.mkdirSync(dir, { recursive: true });
	const tmp = path.join(dir, `.${path.basename(filePath)}.${process.pid}.${Date.now()}.${Math.random().toString(16).slice(2)}.tmp`);
	try {
		fs.writeFileSync(tmp, text, 'utf8');
		try {
			fs.renameSync(tmp, filePath);
		} catch {
			fs.copyFileSync(tmp, filePath);
			fs.unlinkSync(tmp);
		}
	} catch (error) {
		try {
			fs.unlinkSync(tmp);
		} catch {
			// ignore cleanup failure
		}
		throw error;
	}
}

function writeJsonAtomic(filePath, value) {
	writeTextAtomic(filePath, `${JSON.stringify(value, null, 2)}\n`);
}

function removeIfExists(filePath) {
	try {
		fs.unlinkSync(filePath);
	} catch (error) {
		if (!error || error.code !== 'ENOENT') {
			throw error;
		}
	}
}

function appendJournal(filePath, text) {
	let existing = readText(filePath) ?? '';
	if (existing.length > 0 && !existing.endsWith('\n')) {
		existing += '\n';
	}
	writeTextAtomic(filePath, existing + text);
}

export function normalizeActivity(value) {
	const base = {
		version: 1,
		updatedAt: null,
		iteration: 0,
		taskId: null,
		phase: 'idle',
		detail: '',
		nextId: 1,
		agents: [],
		events: [],
	};
	if (!value || typeof value !== 'object' || Array.isArray(value)) {
		return base;
	}
	const merged = { ...base, ...value };
	merged.agents = Array.isArray(value.agents) ? value.agents.filter(Boolean) : [];
	merged.events = Array.isArray(value.events) ? value.events.filter(Boolean) : [];
	return merged;
}

export function parseBacklog(markdown) {
	const tasks = [];
	if (!markdown) {
		return tasks;
	}
	let current = null;
	const finalize = (task) => {
		const fields = task.fields;
		const priorityMatch = /P\d/i.exec(fields.priorytet ?? '');
		return {
			id: task.id,
			title: task.title,
			priority: priorityMatch ? priorityMatch[0].toUpperCase() : '—',
			status: (fields.status ?? 'new').toLowerCase(),
			source: fields['źródło'] ?? fields['zrodlo'] ?? '',
			commit: fields['iteracja / commit'] ?? '',
			evidence: fields['dowód'] ?? fields['dowod'] ?? '',
			problem: fields.problem ?? '',
		};
	};
	for (const line of markdown.split(/\r?\n/)) {
		const heading = /^###\s+(T-\d+)\s+[—–-]\s+(.+?)\s*$/.exec(line);
		if (heading) {
			if (current) {
				tasks.push(finalize(current));
			}
			current = { id: heading[1], title: heading[2], fields: {} };
			continue;
		}
		if (!current) {
			continue;
		}
		const field = /^-\s*([^:]+):\s*(.*)$/.exec(line);
		if (field) {
			current.fields[field[1].trim().toLowerCase()] = field[2].trim();
		}
	}
	if (current) {
		tasks.push(finalize(current));
	}
	return tasks;
}

export function summarizeBacklog(tasks) {
	const counts = { total: tasks.length, done: 0, ready: 0, in_progress: 0, blocked: 0, new: 0, rejected: 0 };
	for (const task of tasks) {
		if (Object.hasOwn(counts, task.status)) {
			counts[task.status] += 1;
		} else {
			counts.new += 1;
		}
	}
	return counts;
}

export function parseJournal(markdown, maxEntries = 8) {
	if (!markdown) {
		return { entries: [], totalEntries: 0 };
	}
	const entries = [];
	let current = null;
	for (const line of markdown.split(/\r?\n/)) {
		if (line.startsWith('## ')) {
			if (current) {
				entries.push(current);
			}
			current = { title: line.slice(3).trim(), lines: [] };
		} else if (current) {
			current.lines.push(line);
		}
	}
	if (current) {
		entries.push(current);
	}
	const cleaned = entries
		.map((entry) => ({ title: entry.title, body: entry.lines.join('\n').trim() }))
		.reverse();
	return { entries: cleaned.slice(0, maxEntries), totalEntries: cleaned.length };
}

export function parseLock(text, now = Date.now()) {
	if (!text || text.trim() === '') {
		return null;
	}
	const fields = {};
	for (const line of text.split(/\r?\n/)) {
		const index = line.indexOf('=');
		if (index > 0) {
			fields[line.slice(0, index).trim()] = line.slice(index + 1).trim();
		}
	}
	const stamp = fields.updated || fields.started || null;
	const parsed = stamp ? Date.parse(stamp) : Number.NaN;
	const ageMs = Number.isFinite(parsed) ? Math.max(0, now - parsed) : null;
	return {
		iteration: fields.iteration ?? null,
		task: fields.task ?? null,
		started: fields.started ?? null,
		updated: fields.updated ?? null,
		ageMs,
		stale: ageMs === null || ageMs > STALE_LOCK_MS,
	};
}

export function readSnapshot(workspaceRoot, options = {}) {
	const now = options.now ?? Date.now();
	const paths = getLoopPaths(workspaceRoot);
	const errors = [];
	const stateResult = readJson(paths.state);
	const activityResult = readJson(paths.activity);
	if (stateResult.error) {
		errors.push(stateResult.error);
	}
	if (activityResult.error) {
		errors.push(activityResult.error);
	}

	let backlogText = null;
	let journalText = null;
	try {
		backlogText = readText(paths.backlog);
	} catch (error) {
		errors.push(`Nie można odczytać backlog.md: ${error.message}`);
	}
	try {
		journalText = readText(paths.journal);
	} catch (error) {
		errors.push(`Nie można odczytać journal.md: ${error.message}`);
	}

	let stopChangedAt = null;
	let stopActive = false;
	try {
		const stat = fs.statSync(paths.stop);
		stopActive = true;
		stopChangedAt = stat.mtime.toISOString();
	} catch {
		// missing STOP is the normal running state
	}

	let lockText = null;
	try {
		lockText = readText(paths.lock);
	} catch (error) {
		errors.push(`Nie można odczytać lock: ${error.message}`);
	}

	const state = stateResult.value && typeof stateResult.value === 'object' && !Array.isArray(stateResult.value)
		? stateResult.value
		: null;
	const activity = normalizeActivity(activityResult.value);
	const tasks = parseBacklog(backlogText);
	const counts = summarizeBacklog(tasks);
	const journal = parseJournal(journalText, 8);
	const lock = parseLock(lockText, now);

	return {
		generatedAt: new Date(now).toISOString(),
		workspaceName: path.basename(path.resolve(workspaceRoot)),
		status: stopActive ? 'stopped' : state?.status ?? 'unknown',
		stop: { active: stopActive, changedAt: stopChangedAt },
		lock,
		state,
		activity,
		backlog: { tasks, counts, total: tasks.length },
		journal,
		errors,
	};
}

function pushEvent(activity, event) {
	const normalized = {
		at: event.at ?? nowLocalIso(),
		iteration: event.iteration ?? activity.iteration ?? null,
		taskId: event.taskId ?? activity.taskId ?? null,
		kind: event.kind ?? 'note',
		agent: event.agent ?? 'Loop Director',
		message: event.message ?? '',
	};
	activity.events = [...activity.events, normalized].slice(-MAX_EVENTS);
	activity.updatedAt = normalized.at;
}

export function stopLoop(workspaceRoot, reason = 'Zatrzymano przez dashboard') {
	const paths = getLoopPaths(workspaceRoot);
	const now = nowLocalIso();
	const safeReason = String(reason ?? '').replace(/[\r\n]+/g, ' ').trim() || 'Zatrzymano przez dashboard';
	writeTextAtomic(paths.stop, `stoppedAt=${now}\nreason=${safeReason}\n`);

	const stateValue = readJson(paths.state).value;
	const state = stateValue && typeof stateValue === 'object' && !Array.isArray(stateValue) ? { ...stateValue } : {};
	state.status = 'stopped';
	state.stoppedAt = now;
	writeJsonAtomic(paths.state, state);

	const activity = normalizeActivity(readJson(paths.activity).value);
	activity.phase = 'stopped';
	activity.detail = safeReason;
	activity.agents = activity.agents.map((entry) => {
		if (entry && entry.status === 'running') {
			return {
				...entry,
				status: 'cancelled',
				updatedAt: now,
				finishedAt: now,
				summary: 'Przerwano przez STOP',
			};
		}
		return entry;
	});
	pushEvent(activity, { at: now, kind: 'stop', agent: 'User', message: safeReason });
	writeJsonAtomic(paths.activity, activity);
	return readSnapshot(workspaceRoot);
}

export function resumeLoop(workspaceRoot, source = 'Dashboard') {
	const paths = getLoopPaths(workspaceRoot);
	const now = nowLocalIso();
	removeIfExists(paths.stop);
	removeIfExists(paths.lock);

	const stateValue = readJson(paths.state).value;
	const state = stateValue && typeof stateValue === 'object' && !Array.isArray(stateValue) ? { ...stateValue } : {};
	state.status = 'running';
	state.mode = 'continuous';
	state.stoppedAt = null;
	state.lastRunAt = now;
	state.heartbeatAt = now;
	state.consecutiveFailures = 0;
	writeJsonAtomic(paths.state, state);

	const activity = normalizeActivity(readJson(paths.activity).value);
	activity.phase = 'resuming';
	activity.detail = 'Pętla wznowiona — oczekiwanie na Loop Director';
	pushEvent(activity, { at: now, kind: 'resume', agent: 'User', message: `Loop resumed (${source})` });
	writeJsonAtomic(paths.activity, activity);

	const date = new Date();
	const pad = (value) => String(value).padStart(2, '0');
	const stamp = `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
	appendJournal(paths.journal, `\n## Wznowienie — ${stamp}\n- Pętla wznowiona przez użytkownika (${source}).\n`);
	return readSnapshot(workspaceRoot);
}
