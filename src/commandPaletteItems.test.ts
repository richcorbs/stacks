import { describe, expect, it, vi } from 'vitest';
import { buildCommandPaletteItems, type CommandPaletteItemOptions } from './commandPaletteItems';

const project = { id: 'p1', name: 'Stacks', path: '/repo', workspaces: [], kanban_source: 'local' as const };
function options(overrides: Partial<CommandPaletteItemOptions> = {}): CommandPaletteItemOptions {
  return {
    store: { projects: [project] }, selectedKanbanProject: project, superthreadEnabled: true, cardTerminal: null, workspaceDirectory: null,
    onCleanUpDoneCards: vi.fn(), onNewProject: vi.fn(), onEditProject: vi.fn(), onDeleteProject: vi.fn(), onOpenSettings: vi.fn(), onRestartApp: vi.fn(),
    onOpenDirectoryInEditor: vi.fn(), onRunOneTimeCommand: vi.fn(), onNewCard: vi.fn(), onDirectProjectWork: vi.fn(),
    onAddProjectNote: vi.fn(), onCardTerminalCommand: vi.fn(), onFocusCardTerminalPane: vi.fn(), onTerminalServiceCommand: vi.fn(), onCheckForUpdates: vi.fn(), ...overrides,
  };
}

describe('command palette items', () => {
  it('contains only board/project commands without a card terminal', () => {
    expect(buildCommandPaletteItems(options()).map((item) => item.id)).toEqual([
      'clean-up-done-cards', 'new-card', 'direct-project-work', 'add-project-note', 'release-project', 'copy-diagnostics', 'new-project', 'edit-project', 'delete-project', 'settings', 'restart-stacks', 'check-for-updates',
    ]);
  });

  it('copies the recent log so a report can carry evidence', () => {
    const onCopyDiagnostics = vi.fn();
    const item = buildCommandPaletteItems(options({ onCopyDiagnostics })).find((candidate) => candidate.id === 'copy-diagnostics');
    expect(item).toMatchObject({ title: 'Copy diagnostics' });
    item?.action();
    expect(onCopyDiagnostics).toHaveBeenCalledOnce();
  });

  it('offers a Check for updates command that forwards to the manual update check', () => {
    const onCheckForUpdates = vi.fn();
    const item = buildCommandPaletteItems(options({ onCheckForUpdates })).find((candidate) => candidate.id === 'check-for-updates');

    expect(item).toMatchObject({
      title: 'Check for updates',
      subtitle: 'Stacks > Check for Updates…',
      keywords: 'update upgrade version release latest newer check updater',
    });
    item?.action();
    expect(onCheckForUpdates).toHaveBeenCalledOnce();
  });

  it('offers global Done cleanup regardless of project, provider or terminal selection', () => {
    for (const selectedKanbanProject of [null, project, { ...project, kanban_source: 'superthread' as const }]) {
      const onCleanUpDoneCards = vi.fn();
      const item = buildCommandPaletteItems(options({ selectedKanbanProject, superthreadEnabled: false, onCleanUpDoneCards }))
        .find((candidate) => candidate.id === 'clean-up-done-cards');
      expect(item).toMatchObject({ title: 'Clean up all Done cards completed more than 7 days ago', danger: true });
      item?.action();
      expect(onCleanUpDoneCards).toHaveBeenCalledOnce();
    }
  });

  it('uses Project Workspace terminology for the primary project checkout action', () => {
    const item = buildCommandPaletteItems(options()).find((candidate) => candidate.id === 'direct-project-work');

    expect(item).toMatchObject({
      title: 'Open Project Workspace',
      keywords: 'project workspace primary checkout agent terminal diff',
    });
    expect(item?.keywords).not.toMatch(/direct/i);
  });

  it('always offers Add project note and forwards the selected project only as a picker preference', () => {
    const withProject = vi.fn();
    const selectedItem = buildCommandPaletteItems(options({ onAddProjectNote: withProject }))
      .find((item) => item.id === 'add-project-note');
    selectedItem?.action();

    expect(selectedItem).toMatchObject({ title: 'Add project note', subtitle: 'Choose a project (Stacks selected)' });
    expect(withProject).toHaveBeenCalledWith(project);

    const withoutProject = vi.fn();
    const unselectedItem = buildCommandPaletteItems(options({ selectedKanbanProject: null, onAddProjectNote: withoutProject }))
      .find((item) => item.id === 'add-project-note');
    unselectedItem?.action();

    expect(unselectedItem).toMatchObject({ title: 'Add project note', subtitle: 'Choose a project' });
    expect(withoutProject).toHaveBeenCalledWith(null);
  });

  it('routes Release only to an enabled project', () => {
    const onRelease = vi.fn();
    buildCommandPaletteItems(options({ onRelease })).find((item) => item.id === 'release-project')?.action();
    expect(onRelease).toHaveBeenCalledWith(null);
    buildCommandPaletteItems(options({ onRelease, selectedKanbanProject: { ...project, releases_enabled: true } })).find((item) => item.id === 'release-project')?.action();
    expect(onRelease).toHaveBeenLastCalledWith(expect.objectContaining({ id: 'p1', releases_enabled: true }));
  });

  it('offers the editor action independently of the card Terminal tab and launches the stable root', () => {
    const onOpenDirectoryInEditor = vi.fn();
    for (const cardTerminal of [null, { cardId: 'c1', active: false, focusedPaneId: 'pane-1', paneIds: ['pane-1'], cwd: '/elsewhere', maximized: false },
      { cardId: 'c1', active: true, focusedPaneId: 'pane-1', paneIds: ['pane-1'], cwd: '/elsewhere', maximized: false }]) {
      const items = buildCommandPaletteItems(options({ workspaceDirectory: '/worktree', cardTerminal, onOpenDirectoryInEditor }));
      expect(items.find((item) => item.id === 'open-directory-editor')?.subtitle).toBe('/worktree');
      items.find((item) => item.id === 'open-directory-editor')?.action();
      expect(items.some((item) => item.id === 'run-one-time-command')).toBe(Boolean(cardTerminal?.active));
    }
    expect(onOpenDirectoryInEditor).toHaveBeenCalledTimes(3);
    expect(onOpenDirectoryInEditor).toHaveBeenCalledWith('/worktree');
    expect(buildCommandPaletteItems(options({ workspaceDirectory: '  ' })).some((item) => item.id === 'open-directory-editor')).toBe(false);
  });

  it('adds focused card terminal commands only in an active Terminal tab', () => {
    const onCardTerminalCommand = vi.fn();
    const items = buildCommandPaletteItems(options({ onCardTerminalCommand, cardTerminal: { cardId: 'c1', active: true, focusedPaneId: 'pane-2', paneIds: ['pane-1', 'pane-2'], cwd: '/worktree', maximized: false } }));
    expect(items.map((item) => item.id)).toEqual(expect.arrayContaining([
      'run-one-time-command', 'split-terminal-right', 'split-terminal-down', 'find-terminal', 'clear-terminal',
      'restart-terminal', 'stop-terminal', 'close-terminal', 'maximize-terminal', 'terminal-pane-1', 'terminal-pane-2',
    ]));
    items.find((item) => item.id === 'restart-terminal')?.action();
    expect(onCardTerminalCommand).toHaveBeenCalledWith('restart');
  });

  it('offers configured server and console pane actions only in an active Terminal tab', () => {
    const onTerminalServiceCommand = vi.fn();
    const terminal = { cardId: 'c1', active: true, focusedPaneId: 'pane-1', paneIds: ['pane-1'], cwd: '/worktree', maximized: false };
    const configured = buildCommandPaletteItems(options({
      onTerminalServiceCommand,
      cardTerminal: { ...terminal, services: {
        server: { configured: true, active: false },
        console: { configured: true, active: true },
      } },
    }));
    expect(configured.map((item) => item.id)).toEqual(expect.arrayContaining(['start-server', 'stop-console', 'restart-console']));
    expect(configured.some((item) => item.id === 'stop-server')).toBe(false);
    configured.find((item) => item.id === 'start-server')?.action();
    configured.find((item) => item.id === 'restart-console')?.action();
    expect(onTerminalServiceCommand).toHaveBeenNthCalledWith(1, 'server', 'start');
    expect(onTerminalServiceCommand).toHaveBeenNthCalledWith(2, 'console', 'restart');

    const unconfigured = buildCommandPaletteItems(options({ cardTerminal: { ...terminal, services: {
      server: { configured: false, active: false },
      console: { configured: false, active: false },
    } } }));
    expect(unconfigured.some((item) => item.id.endsWith('-server') || item.id.endsWith('-console'))).toBe(false);
    const inactive = buildCommandPaletteItems(options({ cardTerminal: { ...terminal, active: false } }));
    expect(inactive.some((item) => item.id === 'start-server')).toBe(false);
  });

  it('uses sentence case while preserving proper names and dynamic values', () => {
    const cwd = '/Users/Rich/Code/StacksAPI';
    const items = buildCommandPaletteItems(options({
      workspaceDirectory: cwd,
      cardTerminal: { cardId: 'c1', active: true, focusedPaneId: 'Pane-A', paneIds: ['Pane-A'], cwd, maximized: false },
    }));
    const item = (id: string) => items.find((candidate) => candidate.id === id);

    expect(item('new-card')).toMatchObject({ title: 'New card', subtitle: 'Add to Stacks' });
    expect(item('restart-stacks')).toMatchObject({ title: 'Restart Stacks', subtitle: 'Relaunch the app and load the installed build' });
    expect(item('open-directory-editor')).toMatchObject({ title: 'Open directory in editor', subtitle: cwd });
    expect(item('run-one-time-command')).toMatchObject({ title: 'Run one-time command', subtitle: `From ${cwd}` });
    expect(item('split-terminal-right')).toMatchObject({ title: 'Split pane right', subtitle: '⌘D' });
  });

  it('omits all legacy workspace, template, custom-command, sidebar, and Developer Services entries', () => {
    const ids = buildCommandPaletteItems(options()).map((item) => item.id).join(' ');
    expect(ids).not.toMatch(/workspace|template|custom|sidebar|diff-panel|pull-requests/);
  });
});
