# Review Slot Companion

**English** · [简体中文](README.zh-CN.md)

Import alongside the [review workbench](../work-plugin-ui/plugin.json) to display extra checklist items and a **Rust review** border around Rust code blocks. Turn on **Hide Rust source** in **Review companion preferences** to replace the source while keeping the border and contributions below. Other languages retain their renderers.

```sh
COPYFILE_DISABLE=1 tar --format=ustar -cf review-slot-companion.tar \
  -C examples/work-plugin-slot-companion plugin.json
```
