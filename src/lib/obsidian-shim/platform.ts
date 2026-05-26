import * as p from '../platform';

// Re-export FUTO's platform flags under Obsidian's `Platform` namespace.
// Plugins use these for "skip this code path on mobile" / "use the small UI here".
// IDs match Obsidian's: https://docs.obsidian.md/Reference/TypeScript+API/Platform

export const Platform = {
  isDesktop: p.isDesktop,
  isMobile: p.isMobile,
  isDesktopApp: p.isDesktop,
  isMobileApp: p.isMobile,
  isIosApp: p.isIOS,
  isAndroidApp: p.isAndroid,
  isMacOS: p.isMac && p.isDesktop,
  isLinux: p.isLinux && p.isDesktop,
  isWin: !p.isMac && !p.isLinux && p.isDesktop,
  // Tablet detection is sloppy in webviews; treat all mobile as phone-shaped.
  isPhone: p.isMobile,
  isTablet: false,
  isSafari: typeof navigator !== 'undefined' && /Safari/.test(navigator.userAgent) && !/Chrome/.test(navigator.userAgent),
} as const;
