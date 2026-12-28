<template>
  <Column class="facts">
    <Row v-if="asset.fields.title" class="row">
      <Text class="label">作品</Text>
      <Text class="value">{{ text(asset.fields.title) }}</Text>
    </Row>
    <Row v-if="asset.fields.volumeNumber" class="row">
      <Text class="label">卷</Text>
      <Text class="value">第 {{ asset.fields.volumeNumber }} 卷</Text>
    </Row>
    <Row v-if="asset.fields.chapterNumber" class="row">
      <Text class="label">话</Text>
      <Text class="value">第 {{ asset.fields.chapterNumber }} 话</Text>
    </Row>
    <Row v-if="asset.fields.chapterTitle" class="row">
      <Text class="label">标题</Text>
      <Text class="value">{{ text(asset.fields.chapterTitle) }}</Text>
    </Row>
    <Row v-if="asset.fields.author" class="row">
      <Text class="label">作者</Text>
      <Text class="value">{{ text(asset.fields.author) }}</Text>
    </Row>
    <Row v-if="asset.fields.publisher" class="row">
      <Text class="label">出版</Text>
      <Text class="value">{{ text(asset.fields.publisher) }}</Text>
    </Row>
    <Row v-if="asset.fields.scanlationGroup" class="row">
      <Text class="label">汉化</Text>
      <Text class="value">{{ text(asset.fields.scanlationGroup) }}</Text>
    </Row>
    <Row v-if="asset.fields.originalTitle" class="row">
      <Text class="label">原名</Text>
      <Text class="value">{{ text(asset.fields.originalTitle) }}</Text>
    </Row>
  </Column>
</template>

<style>
.facts { width: 100%; gap: var(--space-sm); }
.row { width: 100%; gap: var(--space-md); }
.label { width: 72px; flex-shrink: 0; color: var(--text-muted); font-size: 13px; }
.value { flex-grow: 1; flex-shrink: 1; flex-basis: 0; min-width: 0; color: var(--text); font-size: 13px; }
</style>
