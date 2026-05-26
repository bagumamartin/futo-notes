// The Obsidian module. `require('obsidian')` inside a plugin returns this.

export { App, getApp } from './app';
export { Plugin } from './plugin';
export type { PluginManifest, CommandSpec } from './plugin';
export { Vault } from './vault';
export {
  Workspace,
  WorkspaceLeaf,
  MarkdownView,
  TextFileView,
  FileView,
  ItemView,
  View,
} from './workspace';
export { MetadataCache } from './metadataCache';
export type { CachedMetadata, TagCache, LinkCache } from './metadataCache';
export { Editor, getActiveEditorView, setActiveEditorView } from './editor';
export type { EditorPosition, EditorRange } from './editor';
export { editorInfoField } from './editorInfo';
export type { EditorInfo } from './editorInfo';
export { TFile, TFolder, type TAbstractFile } from './tfile';
export { Notice } from './notice';
export { Platform } from './platform';
export { Modal, SuggestModal, FuzzySuggestModal } from './modal';
export {
  Setting,
  SettingGroup,
  PluginSettingTab,
  ToggleComponent,
  TextComponent,
  TextAreaComponent,
  DropdownComponent,
  ButtonComponent,
} from './setting';
export { Menu, MenuItem } from './menu';
export {
  AbstractInputSuggest,
  PopoverSuggest,
  EditorSuggest,
  HoverPopover,
} from './suggest';
export { Events, type EventRef } from './events';
export { requestUrl, type RequestUrlParam, type RequestUrlResponse } from './requestUrl';
export {
  debounce,
  normalizePath,
  setIcon,
  getIcon,
  addIcon,
  getIconIds,
  getIconString,
  getLanguage,
  requireApiVersion,
  apiVersion,
  moment,
  Component,
  MarkdownRenderer,
} from './util';
