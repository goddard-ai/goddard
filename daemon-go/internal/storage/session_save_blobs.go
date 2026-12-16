package storage

import (
	"encoding/json"
	"errors"
)

// externalizeSessionImages operates on detached, validated save candidates.
// Private sessions never write their payloads to the blob store.
func externalizeSessionImages(session sessionFields, blobs *BlobStore) (sessionFields, error) {
	result := cloneSession(session)
	if metadataBool(result, "incognito") || !sessionDetailLoaded(result) {
		return result, nil
	}
	blocks, err := savedObjects(result, "transcript_blocks")
	if err != nil {
		return nil, err
	}
	changed := false
	for _, block := range blocks {
		var content sessionFields
		if err := json.Unmarshal(block["content"], &content); err != nil || content == nil {
			return nil, errors.New("invalid transcript content")
		}
		if metadataString(content, "kind") != "activities" {
			continue
		}
		activities, err := savedObjects(content, "data")
		if err != nil {
			return nil, err
		}
		for _, activity := range activities {
			if len(activity["image_urls"]) == 0 {
				continue
			}
			var images []string
			if json.Unmarshal(activity["image_urls"], &images) != nil || images == nil {
				return nil, errors.New("invalid activity image URLs")
			}
			for i, image := range images {
				stored := blobs.storeDataURL(image)
				if stored != image {
					images[i] = stored
					changed = true
				}
			}
			activity["image_urls"], _ = json.Marshal(images)
		}
		content["data"], _ = json.Marshal(activities)
		block["content"], _ = json.Marshal(content)
	}
	if changed {
		result["transcript_blocks"], err = json.Marshal(blocks)
	}
	return result, err
}

// externalizePreparedTaskStateSave updates only surviving dirty sessions.
// The caller must do this before commit and keep the same blob store available
// for the daemon's grace-period sweep.
func externalizePreparedTaskStateSave(plan *preparedTaskStateSave, blobs *BlobStore) error {
	if plan == nil || plan.cascade == nil || blobs == nil {
		return errors.New("task save blob store is required")
	}
	for i := range plan.cascade.changes {
		candidate, err := externalizeSessionImages(plan.cascade.changes[i].Candidate, blobs)
		if err != nil {
			return err
		}
		plan.cascade.changes[i].Candidate = candidate
	}
	for i, created := range plan.cascade.created {
		if created == nil {
			return errors.New("invalid new session")
		}
		candidate, err := externalizeSessionImages(created.session, blobs)
		if err != nil {
			return err
		}
		replacement, err := prepareNewSessionSave(candidate)
		if err != nil {
			return err
		}
		if replacement == nil {
			return errors.New("new session lost admission")
		}
		plan.cascade.created[i] = replacement
	}
	return nil
}
