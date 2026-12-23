<template>
  <Column class="page">
    <Column class="fields">
      <TextInput v-model="state.title" label="作品" placeholder="作品" @submit="try()" />
      <TextInput v-model="state.episode" label="集数" placeholder="集数" @submit="try()" />
      <TextInput v-model="state.episodeTitle" label="本集标题" placeholder="本集标题" @submit="try()" />
      <Row><Button label="看结果" kind="primary" :disabled="!state.title" @click="try()" /></Row>
    </Column>
    <Text v-if="data.name" class="name">{{ data.name }}</Text>
    <Table v-if="data.name" class="parts" label="用到的内容" :rows="data.rows"
      columns='[{"key":"part","label":"内容","width":120},{"key":"value","label":"填的值"}]' />
  </Column>
</template>

<style>
.page { width: 100%; gap: var(--space-lg); }
.fields { width: 100%; max-width: 420px; gap: var(--space-sm); }
.name { color: var(--text); font-size: 16px; font-weight: 600; }
.parts { width: 100%; max-width: 560px; }
</style>
