import type { Project, Store } from './types';
import type { PaletteItem } from './components/CommandPalette';
import type { CardTerminalContext } from './cardTerminalCommands';
import { cardCreationProjects } from './kanban/projectScope';

export type CommandPaletteItemOptions = {
  store: Store;
  selectedKanbanProject: Project | null;
  superthreadEnabled: boolean;
  cardTerminal: CardTerminalContext | null;
  workspaceDirectory: string | null;
  onNewProject: () => void;
  onEditProject: (project: Project) => void;
  onDeleteProject: (projectId: string) => void;
  onOpenSettings: () => void;
  onRestartApp: () => void;
  onCheckForUpdates: () => void;
  onCopyDiagnostics?: () => void;
  onOpenDirectoryInEditor: (path: string) => void;
  onRunOneTimeCommand: () => void;
  onNewCard: (project: Project | null) => void;
  onDirectProjectWork: (project: Project | null) => void;
  onAddProjectNote: (project: Project | null) => void;
  onRelease?: (project: Project | null) => void;
  onCleanUpDoneCards: () => void;
  onCardTerminalCommand: (command: 'split-right' | 'split-down' | 'search' | 'clear' | 'restart' | 'stop' | 'close' | 'toggle-maximize') => void;
  onFocusCardTerminalPane: (paneId: string) => void;
  onTerminalServiceCommand: (mode: 'server' | 'console', action: 'start' | 'stop' | 'restart') => void;
};

export function buildCommandPaletteItems(options: CommandPaletteItemOptions): PaletteItem[] {
  const { selectedKanbanProject: project, cardTerminal } = options;
  const eligibleProjects = cardCreationProjects(options.store.projects, options.superthreadEnabled);
  const cardProject = project && eligibleProjects.some((candidate) => candidate.id === project.id) ? project : null;
  const items: PaletteItem[] = [
    { id: 'clean-up-done-cards', title: 'Clean up all Done cards completed more than 7 days ago', subtitle: 'All projects · permanent local deletion only', keywords: 'cleanup clean remove delete old completed done cards retention seven days', danger: true, action: options.onCleanUpDoneCards },
    { id: 'new-card', title: 'New card', subtitle: cardProject ? `Add to ${cardProject.name}` : 'Choose a project', keywords: 'new add create local superthread kanban card', action: () => options.onNewCard(cardProject) },
    { id: 'direct-project-work', title: 'Open Project Workspace', subtitle: project ? `Work in ${project.name}` : 'Choose a project', keywords: 'project workspace primary checkout agent terminal diff', action: () => options.onDirectProjectWork(project) },
    { id: 'add-project-note', title: 'Add project note', subtitle: project ? `Choose a project (${project.name} selected)` : 'Choose a project', keywords: 'add write project note notes scratch pad', action: () => options.onAddProjectNote(project) },
    { id: 'release-project', title: 'Open Release', subtitle: project?.releases_enabled ? `Release ${project.name}` : 'Choose a release-enabled project', keywords: 'release deploy pipeline publish', action: () => options.onRelease?.(project?.releases_enabled ? project : null) },
    { id: 'copy-diagnostics', title: 'Copy diagnostics', subtitle: 'Recent app log, for a bug report', keywords: 'diagnostics log logs debug report copy support', action: () => options.onCopyDiagnostics?.() },
    { id: 'new-project', title: 'New project', subtitle: 'Add a project directory', keywords: 'add open folder project', action: options.onNewProject },
    { id: 'edit-project', title: 'Edit project', subtitle: project?.name ?? 'Select a project first', keywords: 'rename path directory project', action: () => { if (project) options.onEditProject(project); } },
    { id: 'delete-project', title: 'Delete project', subtitle: project?.name ?? 'Select a project first', keywords: 'remove delete project directory', danger: true, action: () => { if (project) options.onDeleteProject(project.id); } },
    { id: 'settings', title: 'Settings', subtitle: '⌘,', keywords: 'preferences config font editor confirmations theme color terminal', action: options.onOpenSettings },
    { id: 'restart-stacks', title: 'Restart Stacks', subtitle: 'Relaunch the app and load the installed build', keywords: 'restart reload relaunch app update build', action: options.onRestartApp },
    { id: 'check-for-updates', title: 'Check for updates', subtitle: 'Stacks > Check for Updates…', keywords: 'update upgrade version release latest newer check updater', action: options.onCheckForUpdates },
  ];

  const directory = options.workspaceDirectory?.trim();
  if (directory) items.push({
    id: 'open-directory-editor', title: 'Open directory in editor', subtitle: directory,
    keywords: 'editor project folder directory worktree', action: () => options.onOpenDirectoryInEditor(directory),
  });
  if (!cardTerminal?.active || !cardTerminal.focusedPaneId) return items;
  items.push(
    { id: 'run-one-time-command', title: 'Run one-time command', subtitle: `From ${cardTerminal.cwd ?? 'the focused pane directory'}`, keywords: 'execute temporary command task current directory cwd', action: options.onRunOneTimeCommand },
    { id: 'split-terminal-right', title: 'Split pane right', subtitle: '⌘D', keywords: 'split terminal pane vertical', action: () => options.onCardTerminalCommand('split-right') },
    { id: 'split-terminal-down', title: 'Split pane down', subtitle: '⇧⌘D', keywords: 'split terminal pane horizontal', action: () => options.onCardTerminalCommand('split-down') },
    { id: 'find-terminal', title: 'Search focused pane', subtitle: '⌘F', keywords: 'find search terminal output', action: () => options.onCardTerminalCommand('search') },
    { id: 'clear-terminal', title: 'Clear focused pane', subtitle: '⌘K', keywords: 'clear terminal pane', action: () => options.onCardTerminalCommand('clear') },
    { id: 'restart-terminal', title: 'Restart focused pane', subtitle: 'Restart the terminal process', keywords: 'restart rerun process terminal pane', action: () => options.onCardTerminalCommand('restart') },
    { id: 'stop-terminal', title: 'Stop focused pane', subtitle: 'Terminate the terminal process', keywords: 'kill terminate process terminal pane', danger: true, action: () => options.onCardTerminalCommand('stop') },
    { id: 'close-terminal', title: 'Close focused pane', subtitle: 'Close and remove the terminal pane', keywords: 'remove kill terminal pane', danger: true, action: () => options.onCardTerminalCommand('close') },
  );
  (['server', 'console'] as const).forEach((mode) => {
    const state = cardTerminal.services?.[mode];
    if (!state?.configured) return;
    const label = mode === 'server' ? 'server' : 'console';
    if (state.active) {
      items.push(
        { id: `stop-${mode}`, title: `Stop ${label}`, subtitle: `Stop the ${label} pane`, keywords: `stop ${label} service process terminal pane kill`, danger: true, action: () => options.onTerminalServiceCommand(mode, 'stop') },
        { id: `restart-${mode}`, title: `Restart ${label}`, subtitle: `Stop and start the ${label} pane again`, keywords: `restart ${label} service process terminal pane rerun`, action: () => options.onTerminalServiceCommand(mode, 'restart') },
      );
    } else {
      items.push({ id: `start-${mode}`, title: `Start ${label}`, subtitle: `Run the ${label} command in a terminal pane`, keywords: `start ${label} service process terminal pane run`, action: () => options.onTerminalServiceCommand(mode, 'start') });
    }
  });
  if (cardTerminal.paneIds.length > 1) items.push({
    id: 'maximize-terminal',
    title: cardTerminal.maximized ? 'Restore focused pane' : 'Maximize focused pane',
    subtitle: '⇧⌘↩',
    keywords: 'zoom terminal pane maximize restore',
    action: () => options.onCardTerminalCommand('toggle-maximize'),
  });
  cardTerminal.paneIds.forEach((paneId, index) => items.push({
    id: `terminal-${paneId}`,
    title: `Focus terminal pane ${index + 1}`,
    subtitle: paneId === cardTerminal.focusedPaneId ? 'Current pane' : undefined,
    keywords: 'focus switch terminal pane',
    action: () => options.onFocusCardTerminalPane(paneId),
  }));
  return items;
}
