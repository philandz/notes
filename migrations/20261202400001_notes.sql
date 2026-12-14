-- Notes (Life OS M7): markdown notes, tags, links and versions. ADR-0001 (org = workspace).

CREATE TABLE IF NOT EXISTS notes_notes (
    id         VARCHAR(36)  NOT NULL PRIMARY KEY,
    org_id     VARCHAR(36)  NOT NULL,
    title      VARCHAR(200) NOT NULL,
    body       MEDIUMTEXT   NOT NULL,
    pinned     TINYINT(1)   NOT NULL DEFAULT 0,
    archived   TINYINT(1)   NOT NULL DEFAULT 0,
    created_by VARCHAR(36)  NOT NULL,
    updated_by VARCHAR(36)  NOT NULL,
    created_at BIGINT       NOT NULL,
    updated_at BIGINT       NOT NULL,
    deleted_at BIGINT       NULL,
    version    INT          NOT NULL DEFAULT 1,
    INDEX idx_notes_org (org_id, deleted_at, updated_at)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS notes_tags (
    note_id VARCHAR(36) NOT NULL,
    org_id  VARCHAR(36) NOT NULL,
    tag     VARCHAR(40) NOT NULL,
    PRIMARY KEY (note_id, tag),
    INDEX idx_notes_tags_org (org_id, tag)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

CREATE TABLE IF NOT EXISTS notes_links (
    note_id VARCHAR(36) NOT NULL,
    org_id  VARCHAR(36) NOT NULL,
    kind    VARCHAR(10) NOT NULL,                  -- task | date | project | event | budget | habit
    ref_id  VARCHAR(36) NOT NULL,
    PRIMARY KEY (note_id, kind, ref_id),
    INDEX idx_notes_links_ref (org_id, kind, ref_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

-- Earlier states of a note (the current state lives in notes_notes).
CREATE TABLE IF NOT EXISTS notes_versions (
    note_id    VARCHAR(36)  NOT NULL,
    version    INT          NOT NULL,
    title      VARCHAR(200) NOT NULL,
    body       MEDIUMTEXT   NOT NULL,
    tags       TEXT         NOT NULL,                  -- tags joined by "\n"
    created_by VARCHAR(36)  NOT NULL,
    created_at BIGINT       NOT NULL,
    PRIMARY KEY (note_id, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
