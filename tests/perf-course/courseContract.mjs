// The prescribed shape of the obstacle course.
//
// The course is only a hill worth climbing while the legs and the vault stay
// fixed: a number is comparable to last week's number only if it measured the
// same work. Changing a leg, its parameters, or the vault contract resets the
// hill — bump COURSE_VERSION in the same change so history entries recorded
// under the old course are never silently compared against the new one.

export const COURSE_VERSION = 2;

/**
 * Every leg, in the order the runner must execute them. Order is part of the
 * contract: later legs deliberately run against an app that has already been
 * pushed by the earlier ones (warm caches, a built search index, a monster
 * note that has been edited).
 */
export const LEG_ORDER = [
  'cold-start',
  'jot-first-character',
  'open-monster',
  'typing-monster',
  'note-switching',
  'list-scroll',
  'search-engine',
  'search-ui',
  'typing-under-search-load',
];

/** Vault the course is calibrated against; the runner's CLI defaults match. */
export const COURSE_VAULT = {
  seed: 1,
  noteCount: 5000,
};
