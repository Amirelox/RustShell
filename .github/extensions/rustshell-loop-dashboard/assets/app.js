(() => {
	'use strict';

	const POLL_MS = 1000;

	const STATUS_META = {
		running: { label: 'Działa', cls: 'running' },
		stopped: { label: 'Zatrzymana', cls: 'stopped' },
		blocked: { label: 'Zablokowana', cls: 'blocked' },
		idle: { label: 'Bezczynna', cls: 'idle' },
		unknown: { label: 'Nieznany', cls: 'unknown' },
	};

	const PHASE_STEPS = [
		{ label: 'Wybór', match: ['select', 'wyb', 'plan', 'audit', 'backlog'] },
		{ label: 'Test', match: ['test'] },
		{ label: 'Implementacja', match: ['implement', 'fix', 'refactor', 'edit'] },
		{ label: 'Bramka', match: ['verify', 'gate', 'walid', 'build', 'clippy'] },
		{ label: 'Review', match: ['review'] },
		{ label: 'Commit', match: ['integrat', 'commit', 'finish', 'done'] },
	];

	const KIND_LABELS = {
		'agent-start': 'START',
		'agent-done': 'DONE',
		'agent-failed': 'FAIL',
		'agent-cancelled': 'STOP',
		phase: 'FAZA',
		commit: 'COMMIT',
		stop: 'STOP',
		resume: 'WZNÓW',
		note: 'INFO',
	};

	const els = {
		workspaceName: document.getElementById('workspace-name'),
		statusPill: document.getElementById('status-pill'),
		statusText: document.getElementById('status-text'),
		heartbeat: document.getElementById('heartbeat'),
		stopBtn: document.getElementById('btn-stop'),
		resumeBtn: document.getElementById('btn-resume'),
		bannerArea: document.getElementById('banner-area'),
		kpiIteration: document.getElementById('kpi-iteration'),
		kpiMode: document.getElementById('kpi-mode'),
		kpiDone: document.getElementById('kpi-done'),
		kpiTotal: document.getElementById('kpi-total'),
		kpiReady: document.getElementById('kpi-ready'),
		kpiInProgress: document.getElementById('kpi-in-progress'),
		kpiTask: document.getElementById('kpi-task'),
		kpiTaskTitle: document.getElementById('kpi-task-title'),
		kpiFailures: document.getElementById('kpi-failures'),
		kpiLastTask: document.getElementById('kpi-last-task'),
		kpiBranch: document.getElementById('kpi-branch'),
		kpiLastRun: document.getElementById('kpi-last-run'),
		directorPhase: document.getElementById('director-phase'),
		directorDetail: document.getElementById('director-detail'),
		phaseSteps: document.getElementById('phase-steps'),
		directorMeta: document.getElementById('director-meta'),
		activeCount: document.getElementById('active-count'),
		activeAgents: document.getElementById('active-agents'),
		agentHistory: document.getElementById('agent-history'),
		eventsFeed: document.getElementById('events-feed'),
		taskPriority: document.getElementById('task-priority'),
		taskCard: document.getElementById('task-card'),
		backlogCounts: document.getElementById('backlog-counts'),
		backlogList: document.getElementById('backlog-list'),
		journalCount: document.getElementById('journal-count'),
		journalList: document.getElementById('journal-list'),
		loopFacts: document.getElementById('loop-facts'),
		refreshInfo: document.getElementById('refresh-info'),
	};

	let snapshot = null;
	let busy = false;
	let connectionError = null;
	let notice = null;
	let pollInFlight = false;

	function esc(value) {
		return String(value ?? '').replace(/[&<>"']/g, (char) => {
			switch (char) {
				case '&':
					return '&amp;';
				case '<':
					return '&lt;';
				case '>':
					return '&gt;';
				case '"':
					return '&quot;';
				case "'":
					return '&#39;';
				default:
					return char;
			}
		});
	}

	function parseIso(value) {
		if (!value) {
			return null;
		}
		const time = Date.parse(value);
		return Number.isFinite(time) ? time : null;
	}

	function formatDuration(ms) {
		if (!Number.isFinite(ms)) {
			return '—';
		}
		const safe = Math.max(0, Math.round(ms));
		if (safe < 1000) {
			return `${safe} ms`;
		}
		const totalSeconds = Math.round(safe / 1000);
		if (totalSeconds < 60) {
			return `${totalSeconds} s`;
		}
		const minutes = Math.floor(totalSeconds / 60);
		const seconds = totalSeconds % 60;
		if (minutes < 60) {
			return seconds > 0 ? `${minutes} min ${seconds} s` : `${minutes} min`;
		}
		const hours = Math.floor(minutes / 60);
		return `${hours} h ${minutes % 60} min`;
	}

	function formatAgo(value, now = Date.now()) {
		const time = parseIso(value);
		if (time === null) {
			return '—';
		}
		const diff = Math.max(0, now - time);
		if (diff < 5000) {
			return 'teraz';
		}
		if (diff < 60000) {
			return `${Math.round(diff / 1000)} s temu`;
		}
		if (diff < 3600000) {
			return `${Math.floor(diff / 60000)} min temu`;
		}
		if (diff < 86400000) {
			return `${Math.floor(diff / 3600000)} h temu`;
		}
		return new Date(time).toLocaleDateString('pl-PL');
	}

	function formatElapsed(startValue, endValue, now = Date.now()) {
		const start = parseIso(startValue);
		if (start === null) {
			return '—';
		}
		const end = endValue ? parseIso(endValue) : null;
		return formatDuration((end ?? now) - start);
	}

	function formatClock(value) {
		const time = parseIso(value);
		if (time === null) {
			return '—';
		}
		return new Date(time).toLocaleTimeString('pl-PL', { hour12: false });
	}

	function priorityClass(priority) {
		const value = String(priority ?? '').toLowerCase();
		return ['p0', 'p1', 'p2', 'p3'].includes(value) ? value : 'p3';
	}

	function taskStatusClass(status) {
		const value = String(status ?? '').toLowerCase();
		return ['done', 'ready', 'in_progress', 'blocked', 'new', 'rejected'].includes(value) ? value : 'new';
	}

	function phaseIndex(phase) {
		const value = String(phase ?? '').toLowerCase();
		if (!value || value === 'idle' || value === 'stopped' || value === 'resuming') {
			return -1;
		}
		for (let index = PHASE_STEPS.length - 1; index >= 0; index -= 1) {
			if (PHASE_STEPS[index].match.some((token) => value.includes(token))) {
				return index === PHASE_STEPS.length - 1 && (value.includes('done') || value.includes('finish'))
					? PHASE_STEPS.length
					: index;
			}
		}
		return -1;
	}

	function activeTaskInfo(snap) {
		const state = snap.state ?? {};
		const activity = snap.activity ?? {};
		const tasks = snap.backlog?.tasks ?? [];
		const wantedId = state.activeTask || activity.taskId || null;
		const task = wantedId ? tasks.find((item) => item.id === wantedId) : null;
		const fallback = task ?? tasks.find((item) => item.status === 'in_progress') ?? null;
		return { id: wantedId || fallback?.id || null, task: fallback };
	}

	function renderHeader(snap, now) {
		const meta = STATUS_META[snap.status] ?? STATUS_META.unknown;
		els.statusPill.className = `pill status-${meta.cls}`;
		els.statusText.textContent = meta.label;
		els.workspaceName.textContent = snap.workspaceName || '—';
		const heartbeatAt = snap.state?.heartbeatAt;
		els.heartbeat.textContent = heartbeatAt ? `Heartbeat ${formatAgo(heartbeatAt, now)}` : 'Brak heartbeatu';

		const status = snap.status;
		const stopActive = Boolean(snap.stop?.active) || status === 'stopped';
		els.stopBtn.disabled = busy || stopActive;
		els.resumeBtn.disabled = busy || (!stopActive && status === 'running');

		const updated = formatClock(snap.generatedAt);
		els.refreshInfo.textContent = connectionError
			? `Ostatnia udana aktualizacja: ${updated}`
			: `Ostatnia aktualizacja: ${updated}`;
	}

	function renderBanners(snap, now) {
		const banners = [];
		if (connectionError) {
			banners.push({ cls: 'danger', text: `Brak połączenia z serwerem dashboardu: ${connectionError}` });
		}
		if (Array.isArray(snap.errors) && snap.errors.length > 0) {
			banners.push({ cls: 'warning', text: `Problemy z danymi: ${snap.errors.join(' · ')}` });
		}
		if (snap.stop?.active) {
			banners.push({
				cls: 'warning',
				text: 'STOP aktywny — pętla zatrzyma się po bieżącym kroku. Wpisz „wznów pętlę” w czacie Loop Director, aby kontynuować.',
			});
		} else if (snap.status === 'stopped') {
			banners.push({ cls: 'warning', text: 'Pętla zatrzymana. Wpisz „wznów pętlę” w czacie Loop Director, aby wznowić iteracje.' });
		} else if (snap.status === 'blocked') {
			banners.push({ cls: 'danger', text: 'Pętla zablokowana po seriach błędów — sprawdź journal i backlog.' });
		} else if (snap.status === 'idle') {
			banners.push({ cls: 'info', text: 'Pętla bezczynna — brak gotowych zadań. Wznów pętlę lub zleć audyt nowych zadań.' });
		}
		if (snap.lock?.stale && snap.status === 'running' && !snap.stop?.active) {
			banners.push({
				cls: 'warning',
				text: 'Lock wygląda na nieaktualny (brak heartbeatu ponad 10 min). Loop Director może przejąć go automatycznie.',
			});
		}
		if (notice && now < notice.until) {
			banners.push({ cls: notice.cls, text: notice.text });
		}
		els.bannerArea.innerHTML = banners
			.map((banner) => `<div class="banner ${banner.cls}"><span>${esc(banner.text)}</span></div>`)
			.join('');
	}

	function renderKpis(snap, now) {
		const state = snap.state ?? {};
		const activity = snap.activity ?? {};
		const counts = snap.backlog?.counts ?? {};
		const { id: taskId, task } = activeTaskInfo(snap);

		els.kpiIteration.textContent = state.iteration ?? activity.iteration ?? '—';
		els.kpiMode.textContent = state.mode ? `tryb: ${state.mode}` : 'tryb: —';

		els.kpiDone.textContent = `${counts.done ?? 0}/${counts.total ?? 0}`;
		els.kpiTotal.textContent = `w toku: ${counts.in_progress ?? 0} · blocked: ${counts.blocked ?? 0}`;

		els.kpiReady.textContent = counts.ready ?? 0;
		els.kpiInProgress.textContent = `new: ${counts.new ?? 0} · odrzucone: ${counts.rejected ?? 0}`;

		els.kpiTask.textContent = taskId || '—';
		els.kpiTaskTitle.textContent = task?.title || (taskId ? 'brak karty w backlogu' : '—');

		els.kpiFailures.textContent = state.consecutiveFailures ?? 0;
		els.kpiLastTask.textContent = state.lastTask ? `ostatnio: ${state.lastTask}` : '—';

		els.kpiBranch.textContent = state.branch || '—';
		els.kpiBranch.title = state.branch || '';
		els.kpiLastRun.textContent = state.lastRunAt ? `start: ${formatAgo(state.lastRunAt, now)}` : '—';
	}

	function renderDirector(snap, now) {
		const activity = snap.activity ?? {};
		const state = snap.state ?? {};
		const phase = activity.phase || (state.status === 'running' ? 'idle' : state.status) || '—';
		const detail = activity.detail || 'Brak szczegółów — Loop Director nie zgłosił jeszcze aktywności.';

		els.directorPhase.textContent = phase;
		els.directorPhase.className = `pill ${snap.status === 'running' && !snap.stop?.active ? 'status-running' : 'status-unknown'}`;
		els.directorDetail.textContent = detail;

		const currentStep = phaseIndex(activity.phase);
		els.phaseSteps.innerHTML = PHASE_STEPS.map((step, index) => {
			const cls = index < currentStep ? 'done' : index === currentStep ? 'current' : '';
			return `<span class="step ${cls}"><span class="step-num">${index + 1}</span>${esc(step.label)}</span>`;
		}).join('');

		const meta = [];
		meta.push(`<span class="meta-item">Iteracja <strong>${esc(state.iteration ?? activity.iteration ?? '—')}</strong></span>`);
		meta.push(`<span class="meta-item">Zadanie <strong>${esc(state.activeTask || activity.taskId || '—')}</strong></span>`);
		meta.push(`<span class="meta-item">Tryb <strong>${esc(state.mode ?? '—')}</strong></span>`);
		meta.push(
			`<span class="meta-item">Aktywność <strong>${esc(activity.updatedAt ? formatAgo(activity.updatedAt, now) : '—')}</strong></span>`,
		);
		if (snap.lock) {
			meta.push(
				`<span class="meta-item">Lock <strong>${esc(snap.lock.task || '—')} · ${esc(
					snap.lock.ageMs !== null ? formatDuration(snap.lock.ageMs) : '?',
				)}</strong></span>`,
			);
		}
		els.directorMeta.innerHTML = meta.join('');
	}

	function renderAgents(snap, now) {
		const agents = snap.activity?.agents ?? [];
		const running = agents.filter((agent) => agent.status === 'running').reverse();
		els.activeCount.textContent = String(running.length);

		if (running.length === 0) {
			els.activeAgents.innerHTML =
				'<div class="empty">Brak aktywnych subagentów — Loop Director czeka na wynik albo wybiera kolejny krok.</div>';
		} else {
			els.activeAgents.innerHTML = running
				.map(
					(agent) => `
					<div class="agent-card running">
						<div class="agent-card-head">
							<span class="live-dot" aria-hidden="true"></span>
							<strong>${esc(agent.agent || 'Subagent')}</strong>
							<span class="phase-chip">${esc(agent.phase || 'praca')}</span>
						</div>
						<p class="agent-detail">${esc(agent.detail || '—')}</p>
						<div class="agent-meta">
							<span>${esc(agent.taskId || '—')}</span>
							<span>iter ${esc(agent.iteration ?? '—')}</span>
							<span>${esc(formatElapsed(agent.startedAt, null, now))}</span>
						</div>
					</div>`,
				)
				.join('');
		}

		const finished = agents
			.filter((agent) => agent.status !== 'running')
			.slice(-12)
			.reverse();
		if (finished.length === 0) {
			els.agentHistory.innerHTML = '<div class="empty">Historia pojawi się po pierwszym wywołaniu subagenta.</div>';
		} else {
			els.agentHistory.innerHTML = finished
				.map((agent) => {
					const outcome = String(agent.status || 'done');
					const duration = agent.durationMs ?? (agent.startedAt && agent.finishedAt ? parseIso(agent.finishedAt) - parseIso(agent.startedAt) : null);
					return `
					<div class="history-row">
						<span class="outcome ${esc(outcome)}">${esc(outcome)}</span>
						<div class="history-main">
							<div class="history-top">
								<span>${esc(agent.agent || 'Subagent')}</span>
								<span class="muted small mono">${esc(agent.taskId || '—')}</span>
								<span class="muted small">iter ${esc(agent.iteration ?? '—')}</span>
							</div>
							<div class="history-summary">${esc(agent.summary || agent.detail || '—')}</div>
						</div>
						<span class="history-time" title="${esc(agent.finishedAt || '')}">${esc(
							duration !== null && Number.isFinite(duration) ? formatDuration(duration) : '—',
						)}<br />${esc(agent.finishedAt ? formatAgo(agent.finishedAt, now) : '')}</span>
					</div>`;
				})
				.join('');
		}
	}

	function renderEvents(snap) {
		const events = (snap.activity?.events ?? []).slice(-50).reverse();
		if (events.length === 0) {
			els.eventsFeed.innerHTML = '<li><div class="empty">Brak zdarzeń. Loop Director zapisze je przez tools/agent-loop.ps1.</div></li>';
			return;
		}
		els.eventsFeed.innerHTML = events
			.map((event) => {
				const kind = String(event.kind || 'note');
				const kindLabel = KIND_LABELS[kind] || kind.toUpperCase();
				return `
					<li class="event-row">
						<span class="event-time">${esc(formatClock(event.at))}</span>
						<span class="event-kind ${esc(kind)}">${esc(kindLabel)}</span>
						<span class="event-body">
							<span class="event-agent">${esc(event.agent || '—')}</span>${esc(event.message || '')}${
								event.taskId ? `<span class="event-task">${esc(event.taskId)}</span>` : ''
							}
						</span>
					</li>`;
			})
			.join('');
	}

	function renderTask(snap) {
		const { id: taskId, task } = activeTaskInfo(snap);
		if (!taskId) {
			els.taskPriority.className = 'pill neutral';
			els.taskPriority.textContent = '—';
			els.taskCard.innerHTML = '<div class="empty">Brak aktywnego zadania — Loop Director wybiera kolejne z backlogu.</div>';
			return;
		}
		if (!task) {
			els.taskPriority.className = 'pill neutral';
			els.taskPriority.textContent = '—';
			els.taskCard.innerHTML = `<div class="task-id-row"><span class="task-id">${esc(taskId)}</span></div><div class="empty">Brak karty w backlog.md dla aktywnego zadania.</div>`;
			return;
		}
		els.taskPriority.className = `pill ${priorityClass(task.priority)}`;
		els.taskPriority.textContent = task.priority;
		const sections = [];
		if (task.problem) {
			sections.push(`<div class="task-section"><span class="label">Problem</span>${esc(task.problem)}</div>`);
		}
		if (task.evidence) {
			sections.push(`<div class="task-section"><span class="label">Dowód</span><code>${esc(task.evidence)}</code></div>`);
		}
		if (task.source) {
			sections.push(`<div class="task-section"><span class="label">Źródło</span>${esc(task.source)}</div>`);
		}
		if (task.commit) {
			sections.push(`<div class="task-section"><span class="label">Iteracja / commit</span><code>${esc(task.commit)}</code></div>`);
		}
		els.taskCard.innerHTML = `
			<div class="task-id-row">
				<span class="task-id">${esc(task.id)}</span>
				<span class="pill task-${esc(taskStatusClass(task.status))}">${esc(task.status)}</span>
			</div>
			<div class="task-title">${esc(task.title)}</div>
			${sections.join('')}`;
	}

	function renderBacklog(snap) {
		const tasks = snap.backlog?.tasks ?? [];
		const counts = snap.backlog?.counts ?? {};
		els.backlogCounts.textContent = `done ${counts.done ?? 0} · ready ${counts.ready ?? 0} · in_progress ${
			counts.in_progress ?? 0
		} · blocked ${counts.blocked ?? 0}`;
		if (tasks.length === 0) {
			els.backlogList.innerHTML = '<div class="empty">Brak zadań w backlog.md.</div>';
			return;
		}
		const activeId = (snap.state?.activeTask || snap.activity?.taskId || '').toString();
		const rank = { P0: 0, P1: 1, P2: 2, P3: 3 };
		const sorted = tasks
			.slice()
			.sort((a, b) => (rank[a.priority] ?? 9) - (rank[b.priority] ?? 9) || a.id.localeCompare(b.id));
		els.backlogList.innerHTML = sorted
			.map((task) => {
				const isCurrent = task.id === activeId || task.status === 'in_progress';
				return `
					<div class="backlog-item ${isCurrent ? 'current' : ''} ${task.status === 'done' ? 'done' : ''}">
						<span class="bis-id">${esc(task.id)}</span>
						<div class="bis-main">
							<div class="bis-title">${esc(task.title)}</div>
							<div class="bis-meta">
								<span class="pill ${priorityClass(task.priority)}">${esc(task.priority)}</span>
								<span class="pill task-${esc(taskStatusClass(task.status))}">${esc(task.status)}</span>
								${task.source ? `<span>${esc(task.source)}</span>` : ''}
								${task.commit ? `<span class="bis-commit">${esc(task.commit)}</span>` : ''}
							</div>
						</div>
					</div>`;
			})
			.join('');
	}

	function renderJournal(snap) {
		const journal = snap.journal ?? { entries: [], totalEntries: 0 };
		els.journalCount.textContent = `wpisy: ${journal.totalEntries ?? 0}`;
		if (!journal.entries || journal.entries.length === 0) {
			els.journalList.innerHTML = '<div class="empty">Journal jest pusty.</div>';
			return;
		}
		els.journalList.innerHTML = journal.entries
			.map(
				(entry, index) => `
					<details class="journal-entry" ${index === 0 ? 'open' : ''}>
						<summary>${esc(entry.title)}</summary>
						<div class="journal-body">${esc(entry.body || '—')}</div>
					</details>`,
			)
			.join('');
	}

	function renderFacts(snap, now) {
		const state = snap.state ?? {};
		const baseline = state.baseline && typeof state.baseline === 'object' ? state.baseline : null;
		const rows = [
			['Status', snap.status ?? '—', false],
			['Tryb', state.mode ?? '—', false],
			['Iteracja', state.iteration ?? '—', false],
			['Aktywne zadanie', state.activeTask ?? '—', false],
			['Ostatnie zadanie', state.lastTask ?? '—', false],
			['Gałąź', state.branch ?? '—', false],
			['Heartbeat', state.heartbeatAt ? `${formatAgo(state.heartbeatAt, now)} (${formatClock(state.heartbeatAt)})` : '—', false],
			['STOP', snap.stop?.active ? `aktywny (${formatClock(snap.stop.changedAt)})` : 'brak', false],
			[
				'Lock',
				snap.lock
					? `iter ${snap.lock.iteration ?? '?'} · ${snap.lock.task ?? '?'} · ${
							snap.lock.ageMs !== null ? formatDuration(snap.lock.ageMs) : '?'
						} temu${snap.lock.stale ? ' (stale)' : ''}`
					: 'brak',
				false,
			],
			['Błędy z rzędu', state.consecutiveFailures ?? 0, false],
			[
				'Baseline',
				baseline
					? Object.entries(baseline)
							.map(([key, value]) => `${key}: ${value}`)
							.join(' · ')
					: '—',
				true,
			],
		];
		els.loopFacts.innerHTML = rows
			.map(([label, value, wrap]) => `<dt>${esc(label)}</dt><dd class="${wrap ? 'wrap' : ''}">${esc(value)}</dd>`)
			.join('');
	}

	function render() {
		if (!snapshot) {
			els.refreshInfo.textContent = connectionError ? `Brak połączenia: ${connectionError}` : 'Oczekiwanie na dane…';
			return;
		}
		const now = Date.now();
		renderHeader(snapshot, now);
		renderBanners(snapshot, now);
		renderKpis(snapshot, now);
		renderDirector(snapshot, now);
		renderAgents(snapshot, now);
		renderEvents(snapshot);
		renderTask(snapshot);
		renderBacklog(snapshot);
		renderJournal(snapshot);
		renderFacts(snapshot, now);
	}

	async function sendAction(path, body) {
		if (busy) {
			return;
		}
		busy = true;
		notice = null;
		render();
		try {
			const response = await fetch(path, {
				method: 'POST',
				headers: { 'Content-Type': 'application/json' },
				body: JSON.stringify(body ?? {}),
			});
			let payload = null;
			try {
				payload = await response.json();
			} catch {
				payload = null;
			}
			if (!response.ok) {
				throw new Error(payload?.error || `HTTP ${response.status}`);
			}
			snapshot = payload;
			connectionError = null;
			notice = {
				cls: 'success',
				text: path.endsWith('/stop')
					? 'Zatrzymano pętlę — zapisano .agent-loop/STOP.'
					: 'STOP wyczyszczony — pętla oznaczona jako running (tryb ciągły).',
				until: Date.now() + 5000,
			};
		} catch (error) {
			notice = {
				cls: 'danger',
				text: `Nie udało się wykonać akcji: ${error?.message || 'nieznany błąd'}`,
				until: Date.now() + 7000,
			};
		} finally {
			busy = false;
			render();
		}
	}

	async function poll() {
		if (pollInFlight) {
			return;
		}
		pollInFlight = true;
		try {
			const response = await fetch('/api/state', { cache: 'no-store' });
			if (!response.ok) {
				throw new Error(`HTTP ${response.status}`);
			}
			snapshot = await response.json();
			connectionError = null;
		} catch (error) {
			connectionError = error?.message || 'błąd sieci';
		} finally {
			pollInFlight = false;
			if (notice && Date.now() > notice.until) {
				notice = null;
			}
			render();
		}
	}

	els.stopBtn.addEventListener('click', () => sendAction('/api/stop', { reason: 'Zatrzymano przez dashboard' }));
	els.resumeBtn.addEventListener('click', () => sendAction('/api/resume', {}));

	render();
	poll();
	setInterval(poll, POLL_MS);
})();
