package com.futo.notes.ui.components

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.futo.notes.BuildConfig
import com.futo.notes.NoteItem
import com.futo.notes.ui.theme.FutoRadius
import com.futo.notes.ui.theme.FutoTheme
import com.futo.notes.ui.theme.FutoType

/**
 * PROTOTYPE for github#15 ("optional compact mode"): three candidate note-list
 * row designs, chosen at build time by `-PnoteRowStyle=` so they can be compared
 * side by side on separate emulators.
 *
 * - [NoteRowStyle.CARD] — what ships today: bordered card, 3-line rich preview,
 *   tag pills. ~130.dp tall.
 * - [NoteRowStyle.COMPACT] — the same card, halved: tighter padding, one preview
 *   line, no tag row. Keeps the visual language of the current list.
 * - [NoteRowStyle.FLAT] — card chrome dropped for hairline-separated rows, two
 *   lines of text. This is the shape of the "Self-hosted sync" row the issue
 *   points at.
 * - [NoteRowStyle.DENSE] — one line per note: title, then the preview inline and
 *   dimmed, then the time. Maximum density.
 *
 * When this lands for real it becomes a user setting, not a build flag, and the
 * choice moves into the shared spec — this file is scaffolding for the decision.
 */
enum class NoteRowStyle {
    CARD,
    COMPACT,
    FLAT,
    DENSE;

    /** Flat styles paint their own horizontal padding and want no gap or inset. */
    val isFlat: Boolean get() = this == FLAT || this == DENSE

    companion object {
        val current: NoteRowStyle = when (BuildConfig.NOTE_ROW_STYLE) {
            "compact" -> COMPACT
            "flat" -> FLAT
            "dense" -> DENSE
            else -> CARD
        }
    }
}

/** Renders one note in whichever candidate style this build selected. */
@Composable
fun NoteListRow(
    note: NoteItem,
    onClick: () -> Unit,
    showFolder: Boolean = false,
    modifier: Modifier = Modifier,
    onLongClick: (() -> Unit)? = null,
) {
    when (NoteRowStyle.current) {
        NoteRowStyle.CARD -> NoteCard(note, onClick, showFolder, modifier, onLongClick)
        NoteRowStyle.COMPACT -> NoteCompactCard(note, onClick, showFolder, modifier, onLongClick)
        NoteRowStyle.FLAT -> NoteFlatRow(note, onClick, showFolder, modifier, onLongClick)
        NoteRowStyle.DENSE -> NoteDenseRow(note, onClick, showFolder, modifier, onLongClick)
    }
}

/** Candidate B: the current card at half height — 9.dp padding, one preview line, no tags. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun NoteCompactCard(
    note: NoteItem,
    onClick: () -> Unit,
    showFolder: Boolean,
    modifier: Modifier,
    onLongClick: (() -> Unit)?,
) {
    val c = FutoTheme.colors
    val interaction = remember { MutableInteractionSource() }
    val scale = pressScale(interaction, pressedScale = 0.99f)

    Surface(
        shape = RoundedCornerShape(FutoRadius.md),
        color = c.surface,
        border = BorderStroke(1.dp, c.border),
        modifier = modifier
            .fillMaxWidth()
            .graphicsLayer { scaleX = scale; scaleY = scale }
            .clip(RoundedCornerShape(FutoRadius.md))
            .combinedClickable(
                interactionSource = interaction,
                indication = LocalIndication.current,
                onClick = onClick,
                onLongClick = onLongClick,
            ),
    ) {
        Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 9.dp)) {
            NoteTitleLine(note)
            SecondLine(note, showFolder)
        }
    }
}

/** Candidate C: no card. Hairline-separated rows, title line + one preview line. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun NoteFlatRow(
    note: NoteItem,
    onClick: () -> Unit,
    showFolder: Boolean,
    modifier: Modifier,
    onLongClick: (() -> Unit)?,
) {
    val c = FutoTheme.colors
    val interaction = remember { MutableInteractionSource() }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .combinedClickable(
                interactionSource = interaction,
                indication = LocalIndication.current,
                onClick = onClick,
                onLongClick = onLongClick,
            )
            .padding(horizontal = 16.dp, vertical = 10.dp),
    ) {
        NoteTitleLine(note)
        SecondLine(note, showFolder)
    }
    Spacer(Modifier.fillMaxWidth().height(1.dp).background(c.border))
}

/** Candidate D: one line — title, inline dimmed preview, time. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun NoteDenseRow(
    note: NoteItem,
    onClick: () -> Unit,
    showFolder: Boolean,
    modifier: Modifier,
    onLongClick: (() -> Unit)?,
) {
    val c = FutoTheme.colors
    val interaction = remember { MutableInteractionSource() }
    val trailing = if (showFolder && note.folder.isNotEmpty()) note.folder else note.richPreview

    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier
            .fillMaxWidth()
            .combinedClickable(
                interactionSource = interaction,
                indication = LocalIndication.current,
                onClick = onClick,
                onLongClick = onLongClick,
            )
            .padding(horizontal = 16.dp, vertical = 11.dp),
    ) {
        Text(
            text = note.title,
            style = FutoType.title.copy(fontSize = 15.sp, fontWeight = FontWeight.SemiBold),
            color = c.textPrimary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        if (trailing.isNotBlank()) {
            Spacer(Modifier.size(10.dp))
            Text(
                text = trailing.replace('\n', ' '),
                style = FutoType.small,
                color = c.textTertiary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        } else {
            Spacer(Modifier.weight(1f))
        }
        Spacer(Modifier.size(8.dp))
        Text(
            text = relativeNoteTime(note.modifiedMs),
            style = FutoType.caption,
            color = c.textMuted,
            maxLines = 1,
        )
    }
    Spacer(Modifier.fillMaxWidth().height(1.dp).background(FutoTheme.colors.border))
}

/** Title + relative time, shared by the compact and flat candidates. */
@Composable
private fun NoteTitleLine(note: NoteItem) {
    val c = FutoTheme.colors
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(
            text = note.title,
            style = FutoType.title.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
            color = c.textPrimary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Spacer(Modifier.size(8.dp))
        Text(
            text = relativeNoteTime(note.modifiedMs),
            style = FutoType.caption,
            color = c.textMuted,
            maxLines = 1,
        )
    }
}

/**
 * The single subordinate line: the folder when the list spans folders, otherwise
 * the rich preview flattened to one line. Rendered even when blank so rows in a
 * list keep a uniform height — a compact list whose rows jitter reads as noise.
 */
@Composable
private fun SecondLine(note: NoteItem, showFolder: Boolean) {
    val c = FutoTheme.colors
    val folder = if (showFolder) note.folder else ""
    Spacer(Modifier.height(2.dp))
    if (folder.isNotEmpty()) {
        Text(folder, style = FutoType.caption, color = c.textMuted, maxLines = 1)
    } else {
        Text(
            text = parseInlinePreview(note.richPreview.replace('\n', ' '), codeColor = c.accent),
            style = FutoType.small,
            color = c.textTertiary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** Relative modified time ("3 hours ago"), blank when the store has no timestamp. */
internal fun relativeNoteTime(timeMs: Long): String {
    if (timeMs <= 0L) return ""
    return android.text.format.DateUtils.getRelativeTimeSpanString(
        timeMs,
        System.currentTimeMillis(),
        android.text.format.DateUtils.MINUTE_IN_MILLIS,
    ).toString()
}
