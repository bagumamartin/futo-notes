export function androidLaunchArgs(packageName) {
  return [
    "shell",
    "am",
    "start",
    "-n",
    `${packageName}/com.futo.notes.MainActivity`,
  ];
}

export function editorOpenPlan() {
  return [15, 15, 15];
}

export function resolveEditorSwipe(gesture, container) {
  return {
    x: container.x + container.width * gesture.xFraction,
    y1: container.y + container.height * gesture.y1Fraction,
    y2: container.y + container.height * gesture.y2Fraction,
    durationMs: gesture.durationMs,
  };
}

export function shouldDismissIme(_editorState, imeIsVisible) {
  return imeIsVisible === true;
}

export function caretScenarioPass(native, cm6Clean) {
  return (
    cm6Clean &&
    native.caretOnscreenBefore &&
    native.offsetStable &&
    (!native.caretLineScrolledOff || native.caretOffscreenWhenScrolled) &&
    native.caretReanchoredOnReturn
  );
}
