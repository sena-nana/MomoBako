<template>
  <Column class="page">
    <MediaPlayer class="media" />
    <Row v-if="data" class="bar">
      <Column class="names">
        <Text class="current">{{ asset.name }}</Text>
        <Text v-if="data.changed" class="next">可以改成：{{ data.suggestion }}</Text>
        <Text v-else-if="data.suggestion" class="muted">名字和元数据一致</Text>
        <Text v-else class="muted">填上作品名以后，这里会给出文件名</Text>
      </Column>
      <Button v-if="data.changed" label="改名" icon="edit" kind="subtle" @click="rename()" />
    </Row>
  </Column>
</template>

<style>
.page { width: 100%; height: 100%; }
.media { flex-grow: 1; flex-shrink: 1; min-height: 0; width: 100%; }
.bar { width: 100%; flex-shrink: 0; align-items: center; gap: var(--space-lg); padding: var(--space-md) var(--space-lg); }
.names { flex-grow: 1; flex-shrink: 1; min-width: 0; gap: var(--space-xxs); }
.current { color: var(--text); font-size: 14px; font-weight: 600; }
.next { color: var(--text); font-size: 13px; }
.muted { color: var(--text-muted); font-size: 13px; }
</style>
