<template>
  <Column class="form">
    <Row class="row">
      <Text class="label">分隔</Text>
      <Segmented v-model="state.separator" label="分隔" @change="refresh()"
        options='[{"value":" - ","label":"短横"},{"value":" ","label":"空格"},{"value":"_","label":"下划线"}]' />
    </Row>
    <Column class="slider">
      <Slider v-model="state.digits" :min="1" :max="4" label="集数位数" @change="refresh()" />
    </Column>
    <Switch v-model="state.episodeTitle" label="带本集标题" @change="refresh()" />
    <Text v-if="data" class="sample">例如：{{ data.sample }}</Text>
  </Column>
</template>

<style>
.form { width: 100%; gap: var(--space-md); }
.row { width: 100%; align-items: center; gap: var(--space-md); }
.label { width: 72px; flex-shrink: 0; color: var(--text-muted); font-size: 13px; }
.slider { width: 360px; }
.sample { color: var(--text); font-size: 13px; }
</style>
