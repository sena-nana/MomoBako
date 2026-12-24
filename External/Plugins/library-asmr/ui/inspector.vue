<template>
  <Column class="facts">
    <Row v-if="asset.fields.workTitle" class="row">
      <Text class="label">标题</Text>
      <Text class="value">{{ text(asset.fields.workTitle) }}</Text>
    </Row>
    <Row v-if="asset.fields.circle" class="row">
      <Text class="label">社团</Text>
      <Text class="value">{{ text(asset.fields.circle) }}</Text>
    </Row>
    <Row v-if="asset.fields.voiceActors" class="row">
      <Text class="label">声优</Text>
      <Text class="value">{{ text(asset.fields.voiceActors) }}</Text>
    </Row>
    <Row v-if="asset.fields.releaseDate" class="row">
      <Text class="label">发售</Text>
      <Text class="value">{{ date(asset.fields.releaseDate) }}</Text>
    </Row>
    <Row v-if="asset.fields.lyricStatus" class="row">
      <Text class="label">歌词</Text>
      <Text class="value">{{ asset.fields.lyricStatus == 'local' ? '有' : asset.fields.lyricStatus }}</Text>
    </Row>
  </Column>
</template>

<style>
.facts { width: 100%; gap: var(--space-sm); }
.row { width: 100%; gap: var(--space-md); }
.label { width: 72px; flex-shrink: 0; color: var(--text-muted); font-size: 13px; }
.value { flex-grow: 1; flex-shrink: 1; flex-basis: 0; min-width: 0; color: var(--text); font-size: 13px; }
</style>
