// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';

import '../work_controls.dart';
import '../work_language.dart';
import '../work_theme.dart';
import 'draft_attachment.dart';
import 'html_preview.dart';
import 'message_images.dart';

class AttachmentTile extends StatelessWidget {
  const AttachmentTile({super.key, required this.file, required this.onRemove});

  final DraftAttachment file;
  final VoidCallback? onRemove;

  void _preview(BuildContext context) {
    if (file.text case final text?) {
      if (isHtmlAttachment(file.name)) {
        showHtmlAttachment(context, file.displayName(context: context), text);
        return;
      }
      showWorkPanel<void>(
        context,
        title: file.displayName(context: context),
        builder: (_) =>
            SelectableText(text, contextMenuBuilder: workEditableMenu),
      );
    } else {
      MessageImage.showPreview(context, file.bytes);
    }
  }

  @override
  Widget build(BuildContext context) {
    final name = file.displayName(context: context);
    final preview = InkWell(
      onTap: () => _preview(context),
      child: Container(
        constraints: const BoxConstraints(minHeight: 44),
        padding: const EdgeInsetsDirectional.only(start: 8),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (file.mime == null)
              const Icon(LucideIcons300.fileText, size: 18)
            else
              Image.memory(
                file.bytes,
                width: 32,
                height: 32,
                cacheWidth: 96,
                cacheHeight: 96,
                fit: BoxFit.cover,
                errorBuilder: (_, _, _) =>
                    const Icon(LucideIcons300.image, size: 18),
              ),
            const SizedBox(width: 6),
            Flexible(
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 140),
                child: Text(name, maxLines: 1, overflow: TextOverflow.ellipsis),
              ),
            ),
          ],
        ),
      ),
    );
    return Padding(
      padding: const EdgeInsetsDirectional.only(end: 8),
      child: Material(
        color: Theme.of(context).colorScheme.surfaceContainerHighest,
        borderRadius: workControlRadius,
        clipBehavior: Clip.antiAlias,
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Flexible(child: preview),
            IconButton(
              tooltip: context.tr('移除 ${file.name}', 'Remove $name'),
              onPressed: onRemove,
              icon: const Icon(LucideIcons300.x, size: 16),
            ),
          ],
        ),
      ),
    );
  }
}
