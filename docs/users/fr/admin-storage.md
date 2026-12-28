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
| Clé maîtresse | Dans `.env`, avec une copie ailleurs | La clé de récupération permet de tout relire. Sans clé de récupération, tous vos livres sont perdus |
| Clé de récupération, partie privée | Hors ligne, jamais sur le serveur | Rien, tant que vous avez la clé maîtresse |

Si vous perdez les deux, vos livres sont perdus.

La clé de récupération est facultative, et vivement conseillée. Tant qu'il n'y en a pas,
la page d'administration et le journal du serveur le rappellent.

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
RAYONNE_S3_REGION=eu-west-3
RAYONNE_S3_ENDPOINT=https://s3.eu-west-3.amazonaws.com
RAYONNE_S3_ACCESS_KEY_ID=
RAYONNE_S3_SECRET_ACCESS_KEY=
```

Les clés du fournisseur doivent permettre de lire, d'écrire et de supprimer les objets de
ce bucket, et rien d'autre. Les gros fichiers sont envoyés en plusieurs parties : les clés
doivent aussi permettre de lister et d'arrêter ces envois, pour que ceux qui ont été
interrompus ne laissent rien. Voir
[Large files in S3](../../encryption.md#large-files-in-s3) (en anglais). Pour déplacer des livres déjà enregistrés, voir
[Move the files to S3](../../encryption.md#move-the-files-to-s3) (en anglais).
