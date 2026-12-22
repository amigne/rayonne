-- Conserve le drapeau « normalized » des colonnes personnalisées Calibre
-- (nécessaire pour reconstruire les bonnes tables à l'export).
ALTER TABLE custom_columns ADD COLUMN normalized boolean NOT NULL DEFAULT true;
