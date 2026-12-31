import { DatabaseSync } from 'node:sqlite';
import { existsSync, mkdirSync, readdirSync, renameSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = process.env.MOCK_RECORDINGS || fileURLToPath(new URL('./recordings/', import.meta.url));
const projectName = /^\d{4}-\d\d-\d\d_\d\d-\d\d-\d\d$/;

// Keep the demo schema separate from the recorder schema.
export function saveProject(project) {
  try {
    writeProject(project);
  } catch (error) {
    console.error(error);
    throw { code: -32006, message: 'Cannot save the project. Check the recorder disk.' };
  }
}
function writeProject({ settings, ...project }) {
  if (!projectName.test(project.id)) throw new Error('Invalid project name');
  const dir = join(root, project.id);
  mkdirSync(dir, { recursive: true });
  const db = new DatabaseSync(join(dir, 'project.sqlite3'));
  try {
    db.exec('CREATE TABLE IF NOT EXISTS demo_project (id INTEGER PRIMARY KEY, metadata TEXT, settings TEXT)');
    db.prepare('INSERT OR REPLACE INTO demo_project VALUES (1, ?, ?)').run(
      JSON.stringify(project),
      JSON.stringify(settings),
    );
  } finally {
    db.close();
  }
}

// The recorder keeps deleted projects in the same way.
export function trashProject(id, time) {
  const folder = join(root, '.trash', 'deleted-' + time, 'recordings');
  mkdirSync(folder, { recursive: true });
  renameSync(join(root, id), join(folder, id));
}

export function loadProjects() {
  if (!existsSync(root)) return [];
  const projects = [];
  for (const dir of readdirSync(root, { withFileTypes: true })) {
    if (!dir.isDirectory() || !projectName.test(dir.name)) continue;
    const path = join(root, dir.name, 'project.sqlite3');
    if (!existsSync(path)) continue;
    const db = new DatabaseSync(path, { readOnly: true });
    try {
      const row = db.prepare('SELECT metadata, settings FROM demo_project WHERE id = 1').get();
      const project = JSON.parse(row.metadata);
      if (project.id !== dir.name) throw new Error('Project name mismatch');
      projects.push({ ...project, settings: JSON.parse(row.settings) });
    } finally {
      db.close();
    }
  }
  return projects.sort((a, b) => b.savedAt - a.savedAt);
}
