// Match the framework Material widgets used by the app.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';

import 'conversation/chat_previews.dart';
import 'work_content_actions.dart';
import 'work_controls.dart';
import 'work_language.dart';

Future<void> showWorkChangelog(
  BuildContext context, {
  String? version,
  String? notes,
}) {
  final content = notes == null
      ? rootBundle.loadString('assets/release-notes.md')
      : Future.value(notes);
  return showWorkPanel<void>(
    context,
    title: version == null ? '更新日志' : '更新日志 · $version',
    englishTitle: version == null ? 'Changelog' : 'Changelog · $version',
    builder: (context) => FutureBuilder<String>(
      future: content,
      builder: (context, snapshot) {
        final text = snapshot.data?.trim();
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (snapshot.connectionState != ConnectionState.done)
              const LinearProgressIndicator()
            else if (text == null || text.isEmpty)
              Text(context.tr('暂无更新说明。', 'Release notes are unavailable.'))
            else
              SelectionArea(
                child: MarkdownBody(
                  data: text,
                  builders: chatPreviewBuilders(),
                  onTapLink: (_, href, _) => openWorkWebLink(context, href),
                ),
              ),
            const SizedBox(height: 8),
            Align(
              alignment: AlignmentDirectional.centerStart,
              child: TextButton.icon(
                icon: const Icon(Icons.open_in_new, size: 16),
                onPressed: () => openWorkWebLink(
                  context,
                  'https://github.com/pi-rust/rpi-work/releases',
                ),
                label: Text(context.tr('历史版本', 'Release history')),
              ),
            ),
          ],
        );
      },
    ),
  );
}
