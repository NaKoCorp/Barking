---
title: Écrire la documentation
description: Comment la documentation de Barking est organisée et rédigée, pages, liens, figures, captures, encadrés, étapes, traduction et contrôles de la CI.
---

Cette documentation vit dans le dépôt de Barking, à côté du code, et change dans la même pull request que le code qu'elle décrit. Le site publie le dossier `docs/` de chaque release : une page fusionnée part en ligne avec la release suivante.

## Où vivent les pages

```text
docs/
  toc.yml                  ordre des sections et des pages, commun aux deux langues
  en/<section>/<page>.md   anglais
  fr/<section>/<page>.md   français, mêmes chemins
  assets/screens/<lang>/   captures de l'app, <nom>-light.png et <nom>-dark.png
  deploy/                  exemples de configuration et unités systemd
```

Chaque page existe dans les deux langues, au même chemin. La page d'accueil d'une section est `index.md` ; le titre d'une section est le `title` de son `index.md`.

[`docs/toc.yml`](../../toc.yml) liste les sections dans l'ordre, chacune avec ses pages, par nom sans `.md` :

```yaml
sections:
  - id: start
    pages: [index, concepts, install, limits]
```

Le site suit cet ordre pour la barre latérale et pour les liens « précédent » et « suivant ». Pour ajouter une page, ajoutez-la à `toc.yml` et créez-la dans `en/` et dans `fr/`.

## Frontmatter

Chaque page commence par un titre et une description d'une phrase :

```yaml
---
title: Un relais avec Docker
description: Une phrase, affichée sous le titre et dans les résultats de recherche.
---
```

Le titre est court, avec une majuscule au premier mot seulement et sans point final. La description tient en moins de 160 caractères. N'écrivez pas de titre de niveau 1 : le site le tire du `title`. Les sections commencent à `##`.

## Liens

- **Vers une autre page** : un chemin relatif vers son fichier `.md`, avec une ancre de titre facultative, par exemple `[la commande sync](../cli/reference.md#barking-sync)`. Le lien marche sur GitHub, et le site le réécrit vers la même page, dans la même version et la même langue. Un lien vers une page qui n'existe pas fait échouer la construction du site.
- **Vers un titre** : les ancres sont celles de GitHub, c'est-à-dire le titre en minuscules, les espaces remplacées par des tirets, la ponctuation retirée.
- **Vers un fichier du dépôt** : un chemin relatif depuis la page, par exemple `[compose.yaml](../../../deploy/compose.yaml)`. Le site en fait un lien vers le fichier sur GitHub.

## Figures

Une figure tient sur une ligne à elle seule, avec une ligne vide avant et après :

```text
<!-- figure: concepts-map -->
```

GitHub ne l'affiche pas. Le site la remplace par le dessin de ce nom, dans la langue de la page ; un nom inconnu fait échouer la construction du site, donc une nouvelle figure demande d'abord son dessin côté site. Rédigez le texte autour d'une figure pour que la page se lise sans elle.

## Captures d'écran

Les captures de l'app vont dans `docs/assets/screens/<lang>/` (`en` ou `fr`, chacune montrant l'app dans cette langue), en deux versions : `<nom>-light.png` et `<nom>-dark.png`. Faites le lien vers la version claire, avec un texte alternatif qui dit ce que montre l'écran :

```text
![L'ajout de Sam : le nom, l'empreinte, un champ d'alias et l'interrupteur Envoyer une invitation](../../assets/screens/fr/add-contact-light.png)
```

GitHub affiche la version claire. Le site affiche celle qui correspond au thème du lecteur. Les deux fichiers doivent exister.

## Encadrés

Utilisez la syntaxe de GitHub : le type sur une ligne à lui seul, puis le texte.

```text
> [!WARNING]
> Gardez la phrase de récupération hors ligne.
```

Les types sont `[!NOTE]`, `[!TIP]`, `[!IMPORTANT]` et `[!WARNING]`. Réservez-les à ce que le lecteur ne doit pas manquer.

## Étapes

Une procédure est une liste numérotée dont chaque élément commence par une phrase en gras. Les blocs de code à l'intérieur d'un élément sont indentés au niveau de l'élément :

````text
1. **Créez l'identité.** La commande demande une phrase de passe.

   ```sh
   barking init --name laptop
   ```

2. **Affichez votre carte de contact.**
````

Le site rend une telle liste sous forme de rail d'étapes numérotées.

## Blocs de code

- Chaque bloc de code indique son langage : `sh`, `toml`, `yaml`, `json` ou `text`.
- Les commandes shell n'ont pas d'invite `$ `, pour se copier proprement. Montrez la sortie dans un bloc `text` séparé.
- Les valeurs à remplacer s'écrivent `<comme-ceci>`.

## Style

- Commencez par ce que le lecteur est venu faire. Dites ce qui se passe et pourquoi, puis comment.
- Des paragraphes courts, des mots simples. Pas d'emphase publicitaire (« puissant », « simplement », « facile », « en toute fluidité »).
- Pas de tiret cadratin, dans aucune des deux langues : utilisez deux-points, une virgule, des parenthèses ou une nouvelle phrase.
- Les faits viennent du code. Lisez-le avant d'écrire un nombre, une valeur par défaut, une option ou un comportement, et n'inventez jamais d'utilisateurs, de chiffres ou de mesures.
- Une page qui touche à la sécurité rappelle que Barking est un prototype, sans audit externe, et que les relais voient l'adresse IP des clients.

## Traduction

Écrivez la page française en français, pas comme une traduction mot à mot de la page anglaise.

- Vouvoyez le lecteur, et utilisez les guillemets « ».
- Gardez les termes techniques qu'emploient les développeurs francophones : relais, nœud, paquet, boîte aux lettres, empreinte, phrase de récupération, code de sécurité.
- Les noms de commandes, les options, les noms de fichiers et les clés de configuration restent tels quels.
- Quand vous nommez un bouton ou un écran de l'app, reprenez son libellé français dans [`apple/Barking/fr.lproj/Localizable.strings`](../../../apple/Barking/fr.lproj/Localizable.strings). Par convention maison, les pages françaises citent les libellés de bouton en gras avec une apostrophe droite (`'`), même quand l'app affiche une apostrophe typographique. Les titres d'écran se citent entre « ».

Les deux pages changent dans la même pull request.

## Ce que teste la CI

`scripts/check-docs.sh` tourne dans `scripts/check.sh` et dans la CI. Il vérifie que :

1. chaque page de `docs/en` a sa jumelle dans `docs/fr`, et inversement ;
2. chaque page de `toc.yml` existe dans les deux langues, et chaque page figure dans `toc.yml` ;
3. chaque lien relatif mène à un fichier qui existe (les liens dans les blocs de code et le code en ligne sont ignorés) ;
4. chaque page a un `title` et une `description`.

Lancez-le avant de commiter. Il affiche une ligne par problème :

```sh
scripts/check-docs.sh
```

```text
missing fr/cli/sync.md
broken link in en/cli/index.md: ../cli/nope.md
```

Des tests Rust gardent aussi les pages de référence en phase avec les binaires :

- chaque commande de `barking`, `node …` et `link …` compris, a un titre `### barking <commande>` dans `cli/reference.md`, et chacune de ses options longues apparaît sous ce titre ;
- de même pour `barking-node` dans `server/reference.md`, et chaque clé de [`docs/deploy/barking-node.toml`](../../deploy/barking-node.toml), commentée ou non, apparaît entre accents graves dans `server/configuration.md`, sous `## Premier niveau` ou sous le titre `##` qui nomme sa `[table]` ;
- de même pour `barking-push` : ses commandes et options dans `server/reference.md`, et les clés de [`docs/deploy/barking-push.toml.example`](../../deploy/barking-push.toml.example) dans `server/push.md` ;
- les tableaux de [`server/machine.md`](../server/machine.md) contiennent tous les champs qu'une machine hébergée envoie dans son rapport, son inventaire et son enregistrement, et aucun autre.

Les deux langues sont vérifiées. Ces tests tournent avec les autres ; pour ne lancer qu'eux :

```sh
cargo test -p barking-cli -p barking-node -p barking-push docs_tests
cargo test -p barking-agent the_page_lists
```

Une nouvelle commande, option ou clé de configuration demande donc sa documentation dans la même pull request.
