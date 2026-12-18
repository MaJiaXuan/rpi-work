// Keep the preview on the same Material theme as the conversation.
// ignore: deprecated_member_use
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../work_code_view.dart';
import '../work_language.dart';

bool isHtmlAttachment(String name) {
  final lower = name.toLowerCase();
  return lower.endsWith('.html') || lower.endsWith('.htm');
}

Future<void> showHtmlAttachment(
  BuildContext context,
  String name,
  String source,
) => Navigator.of(context)
    .push<void>(MaterialPageRoute(builder: (_) => _HtmlPreview(name, source)));

class _HtmlPreview extends StatefulWidget {
  const _HtmlPreview(this.name, this.source);

  final String name;
  final String source;

  @override
  State<_HtmlPreview> createState() => _HtmlPreviewState();
}

class _HtmlPreviewState extends State<_HtmlPreview> {
  static const _view = 'rpi_work/html_preview';
  bool _showSource = false;
  late final _code = WorkCodeContent(widget.source);
  // Install policy before parsing any attachment markup. The native instances
  // also disable scripting and block navigation and external resources.
  late final _params = {
    'html':
        '<!doctype html><meta charset="utf-8">'
        '<meta http-equiv="Content-Security-Policy" content="'
        "default-src 'none'; style-src 'unsafe-inline'; img-src data:; "
        "font-src data:; base-uri 'none'; form-action 'none'\">"
        '<meta name="viewport" content="width=device-width, initial-scale=1">'
        '${widget.source}',
  };

  @override
  Widget build(BuildContext context) {
    final platform = Theme.of(context).platform;
    final preview =
        platform == TargetPlatform.android || platform == TargetPlatform.iOS;
    final source = _showSource || !preview;
    return Scaffold(
      appBar: AppBar(
        title: Text(widget.name, maxLines: 1, overflow: TextOverflow.ellipsis),
        actions: [
          if (preview)
            IconButton(
              tooltip: source
                  ? context.tr('预览网页', 'Preview web page')
                  : context.tr('查看源码', 'View source'),
              onPressed: () => setState(() => _showSource = !_showSource),
              icon: Icon(source ? Icons.language : Icons.code),
            ),
        ],
      ),
      body: SafeArea(
        top: false,
        child: source
            ? WorkCodeView(code: _code)
            : platform == TargetPlatform.android
            ? AndroidView(
                viewType: _view,
                creationParams: _params,
                creationParamsCodec: const StandardMessageCodec(),
              )
            : UiKitView(
                viewType: _view,
                creationParams: _params,
                creationParamsCodec: const StandardMessageCodec(),
              ),
      ),
    );
  }
}
