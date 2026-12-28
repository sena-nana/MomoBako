<template>
  <Column class="facts">
    <Row v-if="asset.fields.author" class="row">
      <Text class="label">作者</Text>
      <Text class="value">{{ text(asset.fields.author) }}</Text>
    </Row>
    <Row v-if="asset.fields.series" class="row">
      <Text class="label">系列</Text>
      <Text class="value">{{ text(asset.fields.series) }}</Text>
    </Row>
    <Row v-if="asset.fields.volumeNumber" class="row">
      <Text class="label">次序</Text>
      <Text class="value">第 {{ asset.fields.volumeNumber }} 本</Text>
    </Row>
    <Row v-if="asset.fields.publisher" class="row">
      <Text class="label">出版</Text>
      <Text class="value">{{ text(asset.fields.publisher) }}</Text>
    </Row>
    <Row v-if="asset.fields.publishedAt" class="row">
      <Text class="label">日期</Text>
      <Text class="value">{{ asset.fields.publishedAt }}</Text>
    </Row>
    <Row v-if="asset.fields.language" class="row">
      <Text class="label">语言</Text>
      <Text class="value">{{ text(asset.fields.language) }}</Text>
    </Row>
    <Row v-if="asset.fields.wordCount" class="row">
      <Text class="label">字数</Text>
      <Text class="value">{{ asset.fields.wordCount }}</Text>
    </Row>
    <Row v-if="asset.fields.pageCount" class="row">
      <Text class="label">页数</Text>
      <Text class="value">{{ asset.fields.pageCount }}</Text>
    </Row>
    <Row v-if="asset.fields.isbn" class="row">
      <Text class="label">ISBN</Text>
      <Text class="value">{{ text(asset.fields.isbn) }}</Text>
    </Row>
  </Column>
</template>

<style>
.facts { width: 100%; gap: var(--space-sm); }
.row { width: 100%; gap: var(--space-md); }
.label { width: 72px; flex-shrink: 0; color: var(--text-muted); font-size: 13px; }
.value { flex-grow: 1; flex-shrink: 1; flex-basis: 0; min-width: 0; color: var(--text); font-size: 13px; }
</style>
