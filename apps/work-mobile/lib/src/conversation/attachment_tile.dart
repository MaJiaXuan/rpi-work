// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:lucide_icons_flutter/lucide_icons_300.dart';

import '../work_language.dart';
import 'draft_attachment.dart';

class AttachmentTile extends StatelessWidget {
  const AttachmentTile({super.key, required this.file, required this.onRemove});

  final DraftAttachment file;
  final VoidCallback? onRemove;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsetsDirectional.only(end: 8),
    child: DecoratedBox(
      decoration: BoxDecoration(
        color: Theme.of(context).colorScheme.surfaceContainerHighest,
        borderRadius: BorderRadius.circular(8),
      ),
      child: Padding(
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
                child: Text(
                  file.displayName(context: context),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
            ),
            IconButton(
              tooltip: context.tr(
                '移除 ${file.name}',
                'Remove ${file.displayName(context: context)}',
              ),
              onPressed: onRemove,
              icon: const Icon(LucideIcons300.x, size: 16),
            ),
          ],
        ),
      ),
    ),
  );
}
