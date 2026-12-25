# Stockage et clés

- [Les clés](#les-clés)
- [Créer une clé de récupération](#créer-une-clé-de-récupération)
- [Utiliser un stockage S3](#utiliser-un-stockage-s3)

Les livres et les couvertures sont chiffrés avant d'être enregistrés, sur le disque du
serveur ou dans un stockage S3. Les fiches, les annotations et le texte extrait des
livres sont dans la base de données, qui n'est pas chiffrée : protégez le disque et les
sauvegardes.

## Les clés

| Clé | Où elle se trouve | Si elle est perdue |
|---|---|---|
| Clé maîtresse | Dans `.env`, avec une copie ailleurs | La clé de récupération permet de tout relire |
| Clé de récupération, partie privée | Hors ligne, jamais sur le serveur | Rien, tant que vous avez la clé maîtresse |

Si vous perdez les deux, vos livres sont perdus.

## Créer une clé de récupération

1. De préférence sur un autre ordinateur :

   ```bash
   docker run --rm --network none ghcr.io/amigne/rayonne rayonne generate-recovery-key
   ```

2. Gardez la clé privée dans au moins deux endroits sûrs, par exemple sur papier et dans
   un gestionnaire de mots de passe.
3. Ajoutez à `.env`, sur le serveur, la ligne `RAYONNE_RECOVERY_PUBLIC_KEY=…` affichée,
   puis relancez `docker compose up -d`.

Les livres ajoutés ensuite sont protégés par les deux clés. Pour les livres plus anciens,
et pour récupérer des fichiers ou changer de clé, suivez les
[procédures](../../encryption.md#procedures) (en anglais).

## Utiliser un stockage S3

Ajoutez à `.env`, puis relancez `docker compose up -d` :

```bash
RAYONNE_S3_BUCKET=rayonne
RAYONNE_S3_REGION=us-east-1
RAYONNE_S3_ENDPOINT=https://s3.amazonaws.com
RAYONNE_S3_ACCESS_KEY_ID=
RAYONNE_S3_SECRET_ACCESS_KEY=
```

Les clés du fournisseur doivent permettre de lire, d'écrire et de supprimer les objets de
ce bucket, et rien d'autre. Pour déplacer des livres déjà enregistrés, voir
[Move the files to S3](../../encryption.md#move-the-files-to-s3) (en anglais).
