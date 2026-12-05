//! Every keyboard action gx defines. Keymaps bind keys to these.

use gpui::actions;

actions!(
    gx,
    [
        Submit, Newline, Escape, NewConversation, OpenFolder, NewBlankWorkspace,
        Backspace, BackspaceWord, BackspaceLine, Delete, DeleteWord, DeleteLine,
        Left, Right, SelectLeft, SelectRight, WordLeft, WordRight, SelectWordLeft, SelectWordRight,
        LineStart, LineEnd, SelectLineStart, SelectLineEnd, DocStart, DocEnd, SelectDocStart, SelectDocEnd,
        Up, Down, SelectUp, SelectDown, SelectAll, Copy, Cut, Paste, Undo, Redo, CharacterPalette,
        Complete, CycleMode,
        Quit, CloseWindow, ZoomIn, ZoomOut, ZoomReset, TogglePalette, OpenSettings, OpenExtensions, ExportConversation, CheckForUpdates,
        CycleAppearance, ToggleHistory, ToggleTopbarIcons, Minimize, ToggleBrowser, ToggleChanges, ToggleFiles, ToggleTerminal, SaveFile, Find, FindReplace, SearchWorkspace, Space,
        ToggleComment, ToggleBlockComment, IndentLines, OutdentLines, MoveLineUp, MoveLineDown, CopyLineUp, CopyLineDown,
        DeleteLines, InsertLineBelow, InsertLineAbove, SelectLine, SelectNextOccurrence, FindNext, FindPrevious,
        NewWindow, OpenShortcuts, ToggleSwitcher, SplitRight, SplitDown, TogglePaneZoom, ClosePane, RunApp,
        NextWorkspace, PreviousWorkspace, NavigateBack, NavigateForward, ToggleInbox,
    ]
);
