-- What schema v8 adds: the administrator's post-its and task backlog.
INSERT INTO notes (id, kind, title, body, color, status, pinned, created_at, updated_at, done_at) VALUES
  (1, 'note', 'Chave da arrecadação', 'Está com o porteiro, não com a Câmara.', 'sand', 'open', 1, '2026-01-10T09:00:00.000Z', '2026-01-10T09:00:00.000Z', NULL),
  (2, 'task', 'Pedir orçamento do elevador', NULL, 'blue', 'open', 0, '2026-01-12T10:30:00.000Z', '2026-01-12T10:30:00.000Z', NULL),
  (3, 'task', 'Renovar o seguro do edifício', 'Três propostas: Ária, Lusa, Fidelidade.', 'rose', 'done', 0, '2026-01-05T08:00:00.000Z', '2026-01-20T16:00:00.000Z', '2026-01-20T16:00:00.000Z');
