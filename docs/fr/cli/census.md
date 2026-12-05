---
title: Recensement du réseau
description: Lister les nœuds relais qui répondent sur le réseau avec barking census, en JSON sans aucune adresse et sans identité.
---

`barking census` parcourt le réseau de relais à partir de quelques nœuds d'amorçage et écrit, en JSON, la liste publique des nœuds qui ont répondu. Il alimente la carte publique du réseau. Il n'a besoin d'aucune identité et n'ouvre aucun répertoire de données.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

## Lancer un recensement

Les nœuds d'amorçage viennent de la variable d'environnement `BARKING_SEEDS` : des entrées `<identifiant>@<ip:port>`, séparées par des espaces, des virgules ou des retours à la ligne.

```sh
export BARKING_SEEDS="<identifiant>@203.0.113.7:4433"
barking census --out census.json
```

La commande demande à chaque nœud d'amorçage les nœuds qu'il connaît, puis à chacun de ceux-là, et ainsi de suite, puis demande à chaque nœud trouvé son rapport public. Sur la sortie d'erreur, elle termine par un décompte :

```text
Census: 1 nodes answered, 0 did not
```

| Option | Défaut | Rôle |
|---|---|---|
| `--out <fichier>` | sortie standard | Où écrire le JSON. |
| `--deadline <secondes>` | `600` | Durée maximale de l'ensemble, en secondes. |
| `--ipdb <fichier>` | aucune | Une base d'adresses IP (`ipdb.bin`, produite par `scripts/build-ipdb.sh`) pour situer chaque nœud d'après l'adresse sur laquelle il a répondu. |

Le parcours retient au plus 512 identifiants de nœuds et s'arrête à l'échéance. Dans les deux cas, `truncated` indique s'il s'est arrêté avant la fin.

## Ce que contient le JSON

Le recensement d'un seul relais de test :

<!-- x-release-please-start-version -->
```json
{
  "schema": 1,
  "generated_at": 1796343146,
  "ipdb": null,
  "truncated": false,
  "unreachable": 0,
  "nodes": [
    {
      "id": "DY7GVYJ2",
      "in_table": false,
      "country": null,
      "ip_country": null,
      "asn": null,
      "as_name": null,
      "origin": "unverifiable",
      "software": "0.11.0",
      "protocol": 6,
      "uptime_secs": 0,
      "storage": "low",
      "wake": "low"
    }
  ]
}
```
<!-- x-release-please-end -->

| Champ | Signification |
|---|---|
| `schema` | Version de ce format (1). |
| `generated_at` | Moment du recensement, en secondes Unix. |
| `ipdb` | Mois de la base IP utilisée, ou `null` sans base. |
| `truncated` | Le parcours s'est arrêté avant la fin (plafond de nœuds ou échéance). |
| `unreachable` | Nœuds trouvés mais muets : comptés, pas listés. |
| `id` | Les 8 premiers caractères de l'identifiant du nœud. |
| `in_table` | Un autre nœud de la table le mentionne. |
| `country` | Le pays que le nœud déclare, sinon celui que donne la base IP. |
| `ip_country`, `asn` | Ce que dit la base IP de l'adresse sur laquelle le nœud a répondu. À défaut, `asn` reprend ce que déclare le nœud. |
| `as_name` | Le nom de l'opérateur réseau, quand le nœud en déclare un qui correspond à `asn`. |
| `origin` | `matches`, `mismatch` ou `unverifiable` : l'origine déclarée concorde-t-elle avec la base IP. |
| `software`, `protocol`, `uptime_secs` | Version, version de protocole et durée de fonctionnement que rapporte le nœud. |
| `storage`, `wake` | Remplissage de son stockage de messages et de sa table d'abonnements de réveil : `low`, `medium`, `high` ou `full`. `wake` vaut `null` pour un nœud qui ne prend pas d'abonnements. |

## Ce qu'il n'écrit jamais

La sortie ne contient jamais d'adresse IP, pas même dans un message d'erreur. Les nœuds d'amorçage restent privés eux aussi : une entrée illisible est signalée par sa position (`BARKING_SEEDS: entry 2 is not <id>@<ip:port>`), jamais par son contenu. Les adresses restent en mémoire, le temps de les chercher dans la base IP.

Le recensement se connecte malgré tout à chaque nœud trouvé, depuis votre adresse IP, comme le ferait n'importe quel client.

## Erreurs

| Message | Cause |
|---|---|
| `BARKING_SEEDS is empty: give at least one <id>@<ip:port>` | La variable est absente ou vide. |
| `BARKING_SEEDS: entry <n> is not <id>@<ip:port>` | Une entrée ne se lit pas. |
| `Unreadable IP base: <raison>` | Le fichier `--ipdb` n'est pas une base valide. |

Comme le reste du client, une compilation release écarte les nœuds aux adresses privées. Voir [Nœuds relais](nodes.md#tester-avec-un-relais-local).

## Pour la suite

- [Référence](reference.md#barking-census) pour le synopsis.
- [Nœuds relais](nodes.md), pour ajouter l'un de ces nœuds à votre client.
