# Installer et configurer

- [Ce qu'il faut](#ce-quil-faut)
- [Installer](#installer)
- [Servir en HTTPS](#servir-en-https)
- [Réglages](#réglages)

## Ce qu'il faut

- Un serveur Linux amd64 ou arm64, avec Docker et Docker Compose.
- De la place pour les livres, et environ 2 Go pour les images et le modèle de recherche.
- Un nom de domaine et un proxy HTTPS, si le serveur est accessible depuis Internet.

## Installer

1. Créez un dossier et téléchargez-y le fichier de Docker Compose :

   ```bash
   mkdir rayonne && cd rayonne
   curl -fO https://raw.githubusercontent.com/amigne/rayonne/v0.0.2/docker-compose.yml
   ```

2. Créez la configuration, avec cette version et une nouvelle clé maîtresse :

   ```bash
   (umask 077; set -C; echo "RAYONNE_MASTER_KEY=$(openssl rand -hex 32)" > .env) &&
     echo "RAYONNE_VERSION=0.0.2" >> .env
   ```

3. Ajoutez votre compte dans `.env`. Choisissez un mot de passe d'au moins 8
   caractères, et écrivez-le entre les apostrophes :

   ```bash
   RAYONNE_ADMIN_EMAIL=vous@example.org
   RAYONNE_ADMIN_PASSWORD=''
   ```

4. Démarrez Rayonne :

   ```bash
   docker compose up -d
   ```

5. Ouvrez `http://localhost:8080` et connectez-vous. Retirez ensuite ces deux lignes de
   `.env` : elles ne servent qu'à créer le compte. Relancez `docker compose up -d`, pour que
   le serveur les oublie.

**Gardez une copie de `RAYONNE_MASTER_KEY` ailleurs que sur le serveur.** Sans elle, les
livres sont illisibles. Créez aussi une [clé de récupération](admin-storage.md#créer-une-clé-de-récupération)
avant d'ajouter vos livres : sans elle, tous vos livres sont perdus si la clé maîtresse est
perdue.

## Servir en HTTPS

Rayonne répond en HTTP. Placez devant lui un proxy qui ajoute HTTPS. Avec
[Caddy](https://caddyserver.com), cette configuration suffit :

```
books.example.org {
    reverse_proxy localhost:8080
    header Strict-Transport-Security "max-age=31536000"
}
```

Si votre proxy limite la taille des envois ou la durée des réponses, relevez ces limites :
un livre envoyé depuis le navigateur peut peser 200 Mo, et l'export d'une bibliothèque peut durer longtemps.

Rayonne envoie ses propres en-têtes de sécurité : le proxy ne doit pas les remplacer.

Fermez ensuite le port 8080 aux autres machines. Un pare-feu ne suffit pas, car Docker peut le
contourner : si le proxy est sur le même serveur, ajoutez ceci à `.env`, puis relancez
`docker compose up -d`.

```bash
RAYONNE_PORT=127.0.0.1:8080
```

## Réglages

Ils se trouvent dans `.env`, à côté de `docker-compose.yml`. Après un changement,
relancez `docker compose up -d`. Écrivez entre apostrophes une valeur qui contient un `$`, comme
un mot de passe : sinon, Docker Compose en remplacerait une partie.

| Variable | Rôle |
|---|---|
| `RAYONNE_VERSION` | Version à utiliser. Sans elle, la dernière |
| `RAYONNE_PORT` | Port du serveur, 8080 par défaut. Précédé de `127.0.0.1:`, il ne sert qu'au serveur lui-même |
| `RAYONNE_MASTER_KEY` | Clé qui protège les fichiers. Obligatoire |
| `RAYONNE_RECOVERY_PUBLIC_KEY` | Voir [Stockage et clés](admin-storage.md) |
| `RAYONNE_S3_…` | Voir [Stockage et clés](admin-storage.md#utiliser-un-stockage-s3) |
| `RAYONNE_MAX_UPLOAD_BYTES` | Taille maximale d'un fichier envoyé depuis le navigateur, en octets. 200 Mo par défaut |
| `RAYONNE_CALIBRE_DIR` | Dossier du serveur depuis lequel chacun peut [importer](../../../README.md#calibre-folder-on-the-server) (en anglais). Aucun par défaut |
| `RAYONNE_AUDIT_RETENTION_DAYS` | Durée de conservation du journal d'audit, 365 jours par défaut |
| `RAYONNE_PUBLIC_URL` | Adresse de votre serveur pour ses utilisateurs, par exemple `https://livres.example.org`. Nécessaire pour que chacun [connecte un assistant d'IA](assistants.md) sans jeton. Elle doit être en HTTPS |
| `RAYONNE_API_RATE` | Requêtes que chaque jeton d'API peut faire par minute, 600 par défaut. 0 pour ne pas limiter |
| `RAYONNE_API_ORIGINS` | Sites dont les pages peuvent utiliser l'API de votre serveur, par exemple `https://outil.example.org`. Aucun par défaut |
| `RAYONNE_WEBDAV_LOCAL_HOSTS` | Serveurs de fichiers du réseau local que les imports peuvent lire, par exemple `nas.example.org`. Les autres doivent être joignables sur Internet |

Le reste se règle dans l'interface : menu du compte, puis **Administration**. Ces changements
s'appliquent tout de suite.
